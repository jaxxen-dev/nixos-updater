# SPDX-License-Identifier: MIT
# Copyright (C) 2026 Jaxxen

"""Runs the scripts of .github/workflows/update.yml against a stand-in for GitHub and crates.io."""

import base64
import gzip
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from datetime import UTC, datetime
from pathlib import Path

BOT = "github-actions[bot]"
BASE = "b" * 40
HOUR = 60 * 60
NOW = int(time.time())
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
CRATES = {"serde": "1.0.1", "zbus": "5.1.0"}
NAR = "sha256-" + "A" * 43 + "="


class NotFound(Exception):
    pass


def digest(data):
    return hashlib.sha1(json.dumps(data, sort_keys=True).encode()).hexdigest()


def checksum(name, version):
    return hashlib.sha256(f"{name} {version}".encode()).hexdigest()


def ancestors(commits, sha):
    """The commit itself, and everything it builds on."""
    found, waiting = set(), [sha]
    while waiting:
        commit = waiting.pop()
        if commit not in found:
            found.add(commit)
            waiting += commits[commit]["parents"]
    return found


def github(state, method, path, fields):
    """The parts of GitHub's REST API that the scripts use."""
    path, _, query = path.partition("?")
    refs, commits, pulls, trees = state["refs"], state["commits"], state["pulls"], state["trees"]
    if match := re.fullmatch(r"repos/(nixos/nixpkgs|nix-community/home-manager)/compare/.*", path):
        return {"status": state["upstream"][match[1]]}
    path = path.removeprefix("repos/o/r/")
    if match := re.fullmatch(r"git/refs?/heads/(.*)", path):
        name = match[1]
        if name not in refs:
            raise NotFound
        if method == "GET":
            return {"object": {"sha": refs[name]}}
        if method == "DELETE":
            del refs[name]
            for pull in pulls.values():
                if pull["head"] == name and pull["state"] == "open":
                    pull["state"] = "closed"
            return {}
        if fields["force"] is not True and refs[name] not in ancestors(commits, fields["sha"]):
            sys.exit("Update is not a fast forward (HTTP 422)")
        refs[name] = fields["sha"]
        for pull in pulls.values():
            if pull["base"] == name and refs.get(pull["head"]) in ancestors(commits, refs[name]):
                pull["state"], pull["merged"] = "closed", True
        return {}
    if path == "git/refs":
        name = fields["ref"].removeprefix("refs/heads/")
        assert name not in refs, "Reference already exists (HTTP 422)"
        refs[name] = fields["sha"]
        return {}
    if path == "git/trees":
        items = {item["path"]: [item["mode"], item["content"]] for item in fields["tree"]}
        files = {**trees[fields["base_tree"]], **items}
        trees[digest(files)] = files
        return {"sha": digest(files)}
    if match := re.fullmatch(r"git/trees/(.*)", path):
        assert query == "recursive=1"
        files = trees[commits[refs.get(match[1], match[1])]["tree"]]
        entries = [{"path": name, "mode": mode, "sha": digest(text)} for name, (mode, text) in files.items()]
        return {"truncated": False, "tree": [{**entry, "type": "blob"} for entry in entries]}
    if path == "git/commits":
        assert fields.keys() == {"message", "tree", "parents"}, "GitHub only signs a commit without an author"
        sha = digest([len(commits), fields])
        commits[sha] = {**fields, "author": BOT, "signed": True}
        return {"sha": sha}
    if match := re.fullmatch(r"(git/)?commits/(.*)", path):
        sha = refs.get(match[2], match[2])
        if sha not in commits:
            raise NotFound
        commit, tree = commits[sha], {"sha": commits[sha]["tree"]}
        return {
            "sha": sha,
            "tree": tree,
            "commit": {"tree": tree, "verification": {"verified": commit["signed"]}},
            "parents": [{"sha": parent} for parent in commit["parents"]],
            "author": {"login": commit["author"]},
        }
    if path == "pulls" and method == "GET":
        head = re.search(r"head=o:([^&]*)", query)[1]
        return [{"number": int(n)} for n, pull in pulls.items() if pull["head"] == head and pull["state"] == "open"]
    if path == "pulls":
        assert {fields["head"], fields["base"]} <= refs.keys()
        number = len(pulls) + 1
        pulls[str(number)] = {**fields, "state": "open", "merged": False}
        return {"number": number}
    if match := re.fullmatch(r"pulls/(\d+)", path):
        pulls[match[1]].update(fields)
        return {"merged": pulls[match[1]]["merged"]}
    if match := re.fullmatch(r"statuses/(.*)", path):
        state["statuses"][match[1]] = fields["state"]
        return {}
    if match := re.fullmatch(r"contents/(.*)", path):
        ref = query.removeprefix("ref=")
        if refs.get(ref, ref) not in commits:
            raise NotFound
        return trees[commits[refs.get(ref, ref)]["tree"]][match[1]][1]
    if path.startswith("actions/workflows/update.yml/runs"):
        return {"workflow_runs": state["runs"]}
    if match := re.fullmatch(r"actions/runs/(\d+)/jobs", path):
        return {"jobs": [{"name": name} for name in state["jobs"][match[1]]]}
    sys.exit(f"The stand-in for GitHub doesn't know {method} {path}")


def gh(state, arguments):
    """`gh api`."""
    assert arguments.pop(0) == "api"
    method, path, fields, filter_, silent = None, None, {}, None, False
    while arguments:
        argument = arguments.pop(0)
        if argument == "-X":
            method = arguments.pop(0)
        elif argument in ("-f", "-F"):
            key, _, value = arguments.pop(0).partition("=")
            fields[key] = json.loads(value) if argument == "-F" else value
        elif argument == "--input":
            assert arguments.pop(0) == "-"
            fields = json.load(sys.stdin)
        elif argument == "--jq":
            filter_ = arguments.pop(0)
        elif argument == "-H":
            arguments.pop(0)
        elif argument == "--silent":
            silent = True
        else:
            assert path is None and not argument.startswith("-"), argument
            path = argument
    try:
        answer = github(state, method or ("POST" if fields else "GET"), path, fields)
    except NotFound:
        if not silent:
            print('{"message":"Not Found","status":"404"}')  # the real one puts this where the answer would be
        sys.exit("gh: Not Found (HTTP 404)")
    if silent:
        return
    if isinstance(answer, str):
        sys.stdout.write(answer)
    else:
        subprocess.run(["jq", "-r", filter_ or "."], input=json.dumps(answer), text=True, check=True)


def curl(state, arguments):
    """crates.io's index."""
    match = re.fullmatch(r"https://index\.crates\.io/(?:1|2|3/.|../..)/([a-z0-9_-]+)", arguments[-1])
    if state["down"] or not match or match[1] not in state["crates"]:
        sys.exit("curl: (22) The requested URL returned error: 404")
    for entry in state["crates"][match[1]]:
        print(json.dumps(entry))


def git(state, arguments):
    """The newest nixos-unstable."""
    assert arguments[0] == "ls-remote"
    print(f"{'c' * 40}\trefs/heads/nixos-unstable")


def package(name, version, dependencies=(), member=False):
    lines = ["[[package]]", f'name = "{name}"', f'version = "{version}"']
    if not member:
        lines += [f'source = "{REGISTRY}"', f'checksum = "{checksum(name, version)}"']
    if dependencies:
        lines += ["dependencies = [", *(f' "{dependency}",' for dependency in dependencies), "]"]
    return "\n".join(lines) + "\n"


def cargo_lock(changes=None, member="0.1.0", filler=0):
    """A Cargo.lock with the workspace's package and CRATES, with `changes` to their versions, and
    `filler` more packages that never change."""
    versions = {**{f"filler-{n}": "1.0.0" for n in range(filler)}, **CRATES, **(changes or {})}
    blocks = [package("nixos-updater-helper", member, sorted(versions), member=True)]
    blocks += [package(name, version) for name, version in sorted(versions.items())]
    header = "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\n"
    return header + "version = 4\n" + "".join("\n" + block for block in blocks)


def github_node(owner, repo, rev, modified, ref=None):
    original = {"owner": owner, "repo": repo, "type": "github", **({"ref": ref} if ref else {})}
    locked = {"lastModified": modified, "narHash": NAR, "owner": owner, "repo": repo, "rev": rev, "type": "github"}
    return {"locked": locked, "original": original}


def flake_lock(rev, modified):
    nodes = {
        "nixpkgs": github_node("nixos", "nixpkgs", rev, modified, "nixos-unstable"),
        "root": {"inputs": {"nixpkgs": "nixpkgs"}},
    }
    return json.dumps({"nodes": nodes, "root": "root", "version": 7}, indent=2) + "\n"


def tests_lock(rev, modified, home, home_modified):
    nodes = {
        "home-manager": github_node("nix-community", "home-manager", home, home_modified),
        "nixos-updater": {
            "inputs": {"nixpkgs": ["nixpkgs"]},
            "locked": {"path": "..", "type": "path"},
            "original": {"path": "..", "type": "path"},
            "parent": [],
        },
        "nixpkgs": github_node("nixos", "nixpkgs", rev, modified, "nixos-unstable"),
        "root": {"inputs": {"home-manager": "home-manager", "nixos-updater": "nixos-updater", "nixpkgs": "nixpkgs"}},
    }
    return json.dumps({"nodes": nodes, "root": "root", "version": 7}, indent=2) + "\n"


def published(name, version, age=1000, yanked=False):
    pubtime = datetime.fromtimestamp(NOW - age * HOUR, UTC).strftime("%Y-%m-%dT%H:%M:%SZ")
    return {"name": name, "vers": version, "cksum": checksum(name, version), "yanked": yanked, "pubtime": pubtime}


def encode(files):
    """How update.sh hands files over: compressed, then in base64."""
    return json.dumps({path: base64.b64encode(gzip.compress(text, mtime=0)).decode() for path, text in files.items()})


class Repository:
    def __init__(self, source, latest=BASE, lock_age=1, young=(), filler=0):
        self.directory = Path(tempfile.mkdtemp())
        modified = NOW - lock_age * 24 * HOUR
        self.locks = {
            "Cargo.lock": cargo_lock(filler=filler),
            "flake.lock": flake_lock("a" * 40, modified),
            "tests/flake.lock": tests_lock("a" * 40, modified, "h" * 40, modified),
        }
        checkout = self.directory / "repository"
        (checkout / ".github").mkdir(parents=True)
        (checkout / "tests").mkdir()
        for script in [source / "update.sh", *(source / ".github").glob("*.sh")]:
            self.program(checkout / script.relative_to(source), script.read_text().partition("\n")[2])
        programs = self.directory / "programs"
        programs.mkdir()
        for name in ("gh", "curl", "git"):
            self.program(programs / name, f'exec {sys.executable} -I {Path(__file__).resolve()} {name} "$@"')
        self.program(programs / "sleep", ":")
        real = shutil.which("date")
        self.program(programs / "date", f'if [ "$*" = "-u +%-H" ]; then echo "$FAKE_HOUR"; else exec {real} "$@"; fi')
        files = {**self.locks, "src.rs": "the code"}
        self.state = {
            "refs": {"main": BASE, **({"latest": latest} if latest else {})},
            "trees": {"tree": {name: ["100644", text] for name, text in files.items()}},
            "commits": {BASE: {"tree": "tree", "parents": [], "author": "someone", "signed": True}},
            "pulls": {},
            "statuses": {},
            "runs": [],
            "jobs": {},
            "upstream": {"nixos/nixpkgs": "ahead", "nix-community/home-manager": "ahead"},
            "crates": {
                name: [published(name, version, 10 if name in young else 1000)] for name, version in CRATES.items()
            },
            "down": False,
        }

    @staticmethod
    def program(path, text):
        path.write_text(f"#!{shutil.which('bash')}\n{text}\n")
        path.chmod(0o755)

    def publish(self, name, version, age=1000, yanked=False):
        self.state["crates"][name].append(published(name, version, age, yanked))

    def run(self, script, *arguments, **variables):
        state, output = self.directory / "state.json", self.directory / "output"
        state.write_text(json.dumps(self.state))
        output.write_text("")
        environment = {
            "PATH": f"{self.directory / 'programs'}:{os.environ['PATH']}",
            "STATE": str(state),
            "GITHUB_OUTPUT": str(output),
            "GITHUB_RUN_ID": "100",
            "RUNNER_TEMP": str(self.directory),
            "REPO": "o/r",
            "BASE": BASE,
            "FAKE_HOUR": "0",
            "WANTED": "",
            **variables,
        }
        files = self.state["trees"][self.state["commits"][environment["BASE"]]["tree"]]
        for name in self.locks:
            (self.directory / "repository" / name).write_text(files[name][1])
        command = ["bash", f".github/{script}.sh", *arguments]
        result = subprocess.run(
            command, cwd=self.directory / "repository", env=environment, capture_output=True, text=True
        )
        self.state = json.loads(state.read_text())
        outputs = dict(line.split("=", 1) for line in output.read_text().splitlines())
        return result.returncode, outputs, result.stdout + result.stderr

    def look(self, wanted="", hour=0):
        code, outputs, log = self.run("look", WANTED=wanted, FAKE_HOUR=str(hour))
        assert code == 0, log
        return outputs.get("target"), outputs.get("version")

    def propose(self, target="latest", files=None, title=None, encoded=None):
        if files is None:
            files = next_locks(self) if target == "nixpkgs" else {"Cargo.lock": cargo_lock({"serde": "1.0.2"})}
        if title is None:
            title = "flake, tests: update nixpkgs" if target == "nixpkgs" else "cargo: update dependencies"
        if encoded is None:
            encoded = encode({path: text.encode() for path, text in files.items()})
        return self.run("propose", TARGET=target, TITLE=title, BODY="why", FILES=encoded)

    def land(self, outputs, result="success", target="latest"):
        number, sha = outputs["number"], outputs["sha"]
        return self.run("land", TARGET=target, RESULT=result, SHA=sha, PR=number, RUN="https://run")

    def commit(self, branch, parents=(BASE,), **files):
        """Somebody else's commit on a branch."""
        tree = {**self.state["trees"]["tree"], **{name: ["100644", text] for name, text in files.items()}}
        sha = digest([branch, files])
        self.state["trees"][sha] = tree
        self.state["commits"][sha] = {"tree": sha, "parents": [*parents], "author": "someone", "signed": True}
        self.state["refs"][branch] = sha
        return sha


def next_locks(repository, **changes):
    """The locks of a nixpkgs update, with `changes` to the locked nixpkgs in both."""
    flake, tests = (json.loads(repository.locks[name]) for name in ("flake.lock", "tests/flake.lock"))
    for lock in (flake, tests):
        locked = lock["nodes"]["nixpkgs"]["locked"]
        locked.update({"rev": "c" * 40, "lastModified": locked["lastModified"] + 1, **changes})
    home = tests["nodes"]["home-manager"]["locked"]
    home.update({"rev": "d" * 40, "lastModified": home["lastModified"] + 1})
    return {name: json.dumps(lock, indent=2) + "\n" for name, lock in (("flake.lock", flake), ("tests/flake.lock", tests))}


def check(name, condition, log=""):
    if not condition:
        sys.exit(f"✗ {name}\n{log}")
    print(f"✓ {name}")


def test_look(new):
    def failed(*runs, **options):
        repository = new(**options)
        repository.state["runs"] = [
            {"id": number, "status": "completed", "conclusion": "failure", "head_sha": head}
            for number, head in enumerate(runs, 1)
        ]
        names = ["look", "update latest to newest"]
        repository.state["jobs"] = {str(number): names for number in range(1, len(runs) + 1)}
        return repository

    check("latest is made if there's none", new(latest=None).look(hour=1) == ("latest", "newest"))
    check("even hours update latest", new().look() == ("latest", "newest"))
    check("odd hours update main's crates", new().look(hour=1) == ("cargo", "newest"))
    repository = new()
    repository.commit("latest", **{"src.rs": "older code"})
    check("latest catches up with main first", repository.look(hour=1) == ("latest", "newest"))
    repository = new()
    repository.commit("latest", **{"Cargo.lock": "newer crates"})
    check("but not because of its own crates", repository.look(hour=1) == ("cargo", "newest"))
    check("nixpkgs waits a week", new(lock_age=6).look(hour=1)[0] == "cargo")
    check("then goes first", new(lock_age=8).look() == ("nixpkgs", "c" * 12))

    check("one failure is tried again", failed(BASE).look()[0] == "latest")
    check("two failures wait", failed(BASE, BASE).look() == (None, None))
    check("main's crates don't wait for them", failed(BASE, BASE).look(hour=1)[0] == "cargo")
    check("nor does nixpkgs", failed(BASE, BASE, lock_age=8).look()[0] == "nixpkgs")
    check("nor do failures on an older main", failed("old", "old").look()[0] == "latest")
    check("nor does a run by hand", failed(BASE, BASE).look(wanted="latest")[0] == "latest")
    check("a run by hand picks its target", new().look(wanted="cargo") == ("cargo", "newest"))

    repository = new()
    repository.state["runs"] = [{"id": 99, "status": "in_progress", "conclusion": None, "head_sha": BASE}]
    check("an earlier run goes first", repository.look()[0] is None)
    repository.state["runs"][0]["id"] = 101
    check("a later run doesn't", repository.look()[0] == "latest")
    repository.commit("main", **{"src.rs": "newer code"})
    check("a run that main has left behind does nothing", repository.look()[0] is None)
    for target, hour in (("latest", 1), ("cargo", 0), ("nixpkgs", 0)):
        repository = new()
        repository.state["refs"][f"{target}-update/auto"] = BASE
        check(f"a leftover pull request for {target} is looked at", repository.look(hour=hour) == (target, "newest"))


def test_updates(new):
    newer = cargo_lock({"serde": "1.0.2"})

    repository = new()
    repository.publish("serde", "1.0.2", 1)
    before = repository.commit("latest", **{"Cargo.lock": "an older lock"})
    code, outputs, log = repository.propose()
    state = repository.state
    check("an update becomes a pull request", code == 0 and state["pulls"]["1"]["base"] == "latest", log)
    check("it's on top of both branches", state["commits"][outputs["sha"]]["parents"] == [BASE, before])
    _, again, _ = repository.propose()
    check("trying it again keeps its commit", again == outputs)
    check("and its pull request", [pull["state"] for pull in repository.state["pulls"].values()] == ["open"])
    code, _, log = repository.land(outputs)
    state = repository.state
    check("latest moves to the commit that was tested", state["refs"] == {"main": BASE, "latest": outputs["sha"]}, log)
    check("without losing what it had", code == 0 and before in ancestors(state["commits"], outputs["sha"]))
    check("its pull request is merged", state["pulls"]["1"]["merged"])
    check("its status is on the commit", state["statuses"] == {outputs["sha"]: "success"})
    code, outputs, log = repository.propose()
    check("proposing it once more does nothing", code == 0 and not outputs and len(state["pulls"]) == 1, log)

    code, outputs, log = repository.propose("cargo")
    check("main doesn't take a crate in its 72nd hour", code != 0 and "72 hours" in log, log)
    repository.state["crates"]["serde"][-1] = published("serde", "1.0.2", 73)
    code, outputs, log = repository.propose("cargo", {"Cargo.lock": newer})
    landed, _, more = repository.land(outputs, target="cargo")
    state = repository.state
    check("it does after that", (code, landed) == (0, 0) and state["refs"]["main"] == outputs["sha"], log + more)
    check("on a commit of its own, without latest's history", state["commits"][outputs["sha"]]["parents"] == [BASE])

    repository = new(young=["serde"])
    code, outputs, log = repository.propose("cargo", {"Cargo.lock": cargo_lock({"serde": "1.0.0"})})
    repository.publish("serde", "1.0.0")
    code, outputs, log = repository.propose("cargo", {"Cargo.lock": cargo_lock({"serde": "1.0.0"})})
    check("main goes back from a crate that hasn't waited", code == 0 and outputs, log)

    repository = new(latest=None)
    repository.publish("serde", "1.0.2", 1)
    _, outputs, _ = repository.propose()
    code, _, log = repository.land(outputs)
    check("the first update makes latest", code == 0 and repository.state["refs"]["latest"] == outputs["sha"], log)

    repository = new()
    before = repository.commit("latest", **{"src.rs": "older code"})
    code, outputs, log = repository.propose(title="")
    state = repository.state
    caught_up = state["commits"][state["refs"]["latest"]]
    check("latest catches up without an update", code == 0 and not outputs and caught_up["tree"] == "tree", log)
    check("which keeps its history too", caught_up["parents"] == [BASE, before] and not state["pulls"])

    for target, branch in (("latest", "latest"), ("cargo", "main")):
        repository = new()
        repository.publish("serde", "1.0.2", 100)
        _, outputs, _ = repository.propose(target)
        code, _, _ = repository.land(outputs, result="failure", target=target)
        still_open = repository.state["pulls"][outputs["number"]]["state"] == "open"
        check(f"a failed update of {branch} stays open", code == 1 and still_open)
        check(f"and {branch} stays as it is", repository.state["refs"][branch] == BASE)
        code, outputs, _ = repository.propose(target, title="")
        closed = all(pull["state"] == "closed" for pull in repository.state["pulls"].values())
        check("an unnecessary one is closed", code == 0 and not outputs and closed)

        repository = new()
        repository.publish("serde", "1.0.2", 100)
        _, outputs, _ = repository.propose(target)
        moved = repository.commit("main", **{"src.rs": "newer code"})
        code, _, _ = repository.land(outputs, target=target)
        refs = repository.state["refs"]
        check("it waits if main moved", code == 0 and (refs["main"], refs["latest"]) == (moved, BASE))

    repository = new()
    code, outputs, log = repository.propose("nixpkgs")
    landed, _, more = repository.land(outputs, target="nixpkgs")
    check("a nixpkgs update lands on main", (code, landed) == (0, 0), log + more)
    check("with only its own change", repository.state["refs"] == {"main": outputs["sha"], "latest": BASE})
    files = repository.state["trees"][repository.state["commits"][outputs["sha"]]["tree"]]
    check("in both locks", all(files[name][1] == text for name, text in next_locks(repository).items()))

    repository = new(filler=2000)
    big = cargo_lock({"serde": "1.0.2"}, filler=2000)
    repository.publish("serde", "1.0.2", 100)
    code, outputs, log = repository.propose("cargo", {"Cargo.lock": big})
    landed, _, more = repository.land(outputs, target="cargo")
    files = repository.state["trees"][repository.state["commits"][outputs.get("sha", BASE)]["tree"]]
    passed = (code, landed) == (0, 0) and files["Cargo.lock"][1] == big
    check(f"a {len(big) // 1024} KiB lock, more than an argument can hold, lands whole", passed, log + more)

    repository = new()
    code, outputs, log = repository.propose("nixpkgs", next_locks(repository, owner="NixOS"))
    check("an owner spelled in another case is the same one", code == 0 and outputs, log)


def test_attacks(new):
    good = cargo_lock({"serde": "1.0.2"})
    serde_sum = checksum("serde", "1.0.2")

    def refused(name, reason, target="latest", files=None, title=None, setup=None):
        repository = new()
        repository.publish("serde", "1.0.2", 100)
        if setup:
            setup(repository)
        code, outputs, log = repository.propose(target, files, title)
        refs = repository.state["refs"]
        check(f"refused: {name}", code != 0 and not outputs and reason in log and len(refs) == 2, log)

    for name, text in {
        "a crate from git": good.replace(f'source = "{REGISTRY}"', 'source = "git+https://example.net/s#abc"', 1),
        "a crate from another registry": good.replace(REGISTRY, "registry+https://example.net/index", 1),
        "a patch": good + '\n[[patch.unused]]\nname = "serde"\nversion = "9.0.0"\n',
        "metadata": good + '\n[metadata]\n"checksum serde" = "x"\n',
        "a changed header": good.replace("# It is not", "# It is now", 1),
        "a crate with two checksums": good.replace(serde_sum, f'{serde_sum}"\nchecksum = "{"0" * 64}', 1),
        "a crate without a checksum": good.replace(f'checksum = "{serde_sum}"\n', ""),
        "a crate with two versions": good.replace('version = "1.0.2"', 'version = "1.0.2"\nversion = "1.0.3"', 1),
        "a checksum crates.io doesn't have": good.replace(serde_sum, "f" * 64),
        "a version crates.io doesn't have": cargo_lock({"serde": "1.0.9"}),
        "a changed workspace": cargo_lock({"serde": "1.0.2"}, member="0.2.0"),
        "a new dependency of the workspace": good.replace(' "serde",', ' "evil",\n "serde",', 1),
        "the same lock": cargo_lock(),
    }.items():
        for target in ("latest", "cargo"):
            refused(f"{name}, for {target}", "guard refuses", target, {"Cargo.lock": text})

    def yank(repository):
        repository.state["crates"]["serde"][-1]["yanked"] = True

    def older(repository):
        repository.publish("serde", "1.0.0")

    for target in ("latest", "cargo"):
        refused(f"a yanked version, for {target}", "yanked", target, setup=yank)
        refused(f"an older version, for {target}", "goes back", target, {"Cargo.lock": cargo_lock({"serde": "1.0.0"})}, setup=older)
        extra = {"Cargo.lock": good, "flake.nix": "evil"}
        refused(f"another file, for {target}", "no business", target, extra)
        refused(f"a title that isn't an update's, for {target}", "isn't the title", target, title="an update\n\nevil")
    for name, reason, encoded in (
        ("a lock that unpacks far bigger than any", "far bigger", encode({"Cargo.lock": b"0" * (5 << 20)})),
        ("a lock that isn't compressed", "doesn't unpack", json.dumps({"Cargo.lock": base64.b64encode(good.encode()).decode()})),
    ):
        repository = new()
        code, outputs, log = repository.propose("cargo", encoded=encoded)
        check(f"refused: {name}", code != 0 and not outputs and reason in log, log)
    refused(
        "main skipping the wait",
        "72 hours",
        "cargo",
        setup=lambda r: r.state["crates"]["serde"].__setitem__(-1, published("serde", "1.0.2", 71)),
    )
    young = {"Cargo.lock": cargo_lock({"serde": "1.0.2", "zbus": "5.1.1"})}
    refused("main skipping the wait for one crate", "72 hours", "cargo", young, setup=lambda r: r.publish("zbus", "5.1.1", 71))

    def nixpkgs(name, reason, setup=None, **changes):
        repository = new()
        if setup:
            setup(repository)
        files = next_locks(repository, **changes)
        code, outputs, log = repository.propose("nixpkgs", files)
        check(f"refused: {name}", code != 0 and not outputs and reason in log, log)

    nixpkgs("nixpkgs from somebody else", "guard refuses", owner="evil")
    nixpkgs("an older nixpkgs", "guard refuses", lastModified=1)
    nixpkgs("something that isn't a revision", "guard refuses", rev="main")
    for name, upstream in (("nixpkgs", "nixos/nixpkgs"), ("home-manager", "nix-community/home-manager")):
        nixpkgs(f"a commit from a fork of {name}", "isn't on", lambda r, u=upstream: r.state["upstream"].update({u: "diverged"}))
    repository = new()
    files = next_locks(repository)
    files["tests/flake.lock"] = files["tests/flake.lock"].replace("c" * 40, "e" * 40)
    code, outputs, log = repository.propose("nixpkgs", files)
    check("refused: tests on another nixpkgs", code != 0 and "guard refuses" in log, log)
    files = next_locks(repository)
    files["tests/flake.lock"] = files["tests/flake.lock"].replace('"path": ".."', '"path": "/etc"')
    code, outputs, log = repository.propose("nixpkgs", files)
    check("refused: something else in tests/flake.lock", code != 0 and "guard refuses" in log, log)

    def tampered(name, target, reason, files=None, later=None, **changes):
        repository = new()
        repository.publish("serde", "1.0.2", 100)
        repository.commit("latest", **{"Cargo.lock": "an older lock"})
        _, outputs, _ = repository.propose(target)
        commit = repository.state["commits"][outputs["sha"]]
        if files:
            repository.state["trees"]["evil"] = {**repository.state["trees"][commit["tree"]], **files}
            commit["tree"] = "evil"
        commit.update(changes)
        if later:
            later(repository)
        refs = {**repository.state["refs"]}
        code, _, log = repository.land(outputs, target=target)
        stayed = all(repository.state["refs"][branch] == refs[branch] for branch in ("main", "latest"))
        check(f"not landed on {target}: {name}", code != 0 and stayed and reason in log, log)

    for target in ("latest", "cargo"):
        for name, reason, files in (
            ("a commit that changes another file", "changes other files", {"src.rs": ["100644", "evil"]}),
            ("a commit that adds a file", "changes other files", {".github/workflows/e.yml": ["100644", "evil"]}),
            ("Cargo.lock as a link", "changes other files", {"Cargo.lock": ["120000", good]}),
            ("a lock swapped after the proposal", "guard refuses", {"Cargo.lock": ["100644", good.replace(serde_sum, "f" * 64)]}),
        ):
            tampered(name, target, reason, files)
        tampered("somebody else's commit", target, "somebody else made it", author="evil")
        tampered("a commit GitHub didn't sign", target, "did not sign it", signed=False)
        tampered("a commit on top of something else", target, "on top of what is there", parents=[BASE, BASE])
        tampered("a crate crates.io yanked during the checks", target, "yanked", later=yank)
    tampered("a nixpkgs lock swapped after the proposal", "nixpkgs", "guard refuses", {"tests/flake.lock": ["100644", "{}"]})


if sys.argv[1] in ("gh", "curl", "git"):
    state_file = Path(os.environ["STATE"])
    state = json.loads(state_file.read_text())
    {"gh": gh, "curl": curl, "git": git}[sys.argv[1]](state, sys.argv[2:])
    state_file.write_text(json.dumps(state))
else:
    source = Path(sys.argv[1])
    for test in (test_look, test_updates, test_attacks):
        test(lambda *arguments, **options: Repository(source, *arguments, **options))
