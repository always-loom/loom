"""Run Cargo libtest and report the results to CircleCI in JUnit format."""

import ctypes
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import xml.etree.ElementTree as xml


RUNNING = re.compile(r"^\s*Running .+ \((.+)\)$")
DOCTESTS = re.compile(r"^\s*Doc-tests (\S+)$")
TEST = re.compile(r"^test (.+) \.\.\. (ok|FAILED|ignored)(?:, .*)?$")


# The Docker runner kernel may predate the Landlock ABI 10 required by Nonius's sandbox.
LANDLOCK_TESTS = {
    "crates/core/tests/core_agent.rs": ("assembled_core_runs_custom_tool_after_approval",),
    "crates/custom_tools/src/lib.rs": (
        "runner::tests::executes_arguments_without_resplitting",
        "runner::tests::reports_nonzero_exit_as_output",
        "runner::tests::runs_relative_program_from_workspace",
        "runner::tests::sandbox_blocks_writes_outside_workspace",
        "runner::tests::timeout_stops_the_process",
    ),
    "crates/sandbox/src/lib.rs": (
        "linux::tests::read_only_denies_workspace_writes",
        "linux::tests::workspace_policy_denies_network_connects",
        "linux::tests::workspace_symlink_cannot_grant_writes_outside_the_root",
        "linux::tests::workspace_write_is_allowed_but_outside_write_is_denied",
    ),
    "crates/tools/src/lib.rs": ("shell::tests::landlock_blocks_shell_writes_outside_the_workspace",),
}


def landlock_skips(selected):
    if sys.platform != "linux" or platform.machine() not in {"x86_64", "aarch64"}:
        return {}
    # Syscall number for landlock_create_ruleset on x86_64 and aarch64. Flag 1 queries the ABI version.
    syscall = ctypes.CDLL(None).syscall
    syscall.restype = ctypes.c_long
    abi = syscall(ctypes.c_long(444), ctypes.c_void_p(), ctypes.c_size_t(), ctypes.c_uint(1))
    if abi >= 10:
        return {}
    return {path: cases for path, cases in LANDLOCK_TESTS.items() if path in selected}


def workspace_targets():
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"]
    ))
    return {
        relative(target["src_path"]): (package["name"], target)
        for package in metadata["packages"]
        for target in package["targets"]
        if target["test"] or target["doctest"]
    }


def relative(path):
    return Path(path).resolve().relative_to(Path.cwd()).as_posix()


def discover():
    # Cargo discovers every target, and --list reads the test names from libtest.
    compiled = subprocess.check_output([
        "cargo", "test", "--workspace", "--locked", "--no-run", "--message-format=json",
    ], text=True)
    binaries = {}
    for line in compiled.splitlines():
        artifact = json.loads(line)
        if (artifact["reason"] == "compiler-artifact" and artifact["profile"]["test"]
                and artifact["executable"]):
            binary = artifact["executable"]
            directory = Path(artifact["manifest_path"]).parent
            tests = subprocess.check_output(
                [binary, "--list", "--format", "terse"], text=True, cwd=directory,
            )
            if any(test.endswith(": test") for test in tests.splitlines()):
                binaries[relative(artifact["target"]["src_path"])] = (binary, directory)

    return binaries


def doc_targets(targets):
    return {
        target["name"].replace("-", "_"): source
        for source, (_, target) in targets.items()
        if target["doctest"]
    }


def collect(command, doctest_sources, report, source=None, cwd=None):
    executables = {}
    suite = xml.SubElement(report, "testsuite", name=source, file=source) if source else None
    with subprocess.Popen(
        command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, cwd=cwd,
        encoding="utf-8", errors="replace", env={**os.environ, "CARGO_TERM_COLOR": "never"},
    ) as process:
        for raw in process.stdout:
            line = raw.rstrip("\n")
            if line.startswith("{"):
                try:
                    message = json.loads(line)
                except json.JSONDecodeError:
                    print(line, flush=True)
                    continue
                if message.get("reason") == "compiler-artifact":
                    if message["profile"]["test"] and message["executable"]:
                        executables[Path(message["executable"]).resolve()] = relative(
                            message["target"]["src_path"]
                        )
                elif message.get("reason") == "compiler-message":
                    print(message["message"].get("rendered") or message["message"]["message"], end="")
                continue

            print(line, flush=True)
            running = RUNNING.fullmatch(line)
            doctests = DOCTESTS.fullmatch(line)
            if running or doctests:
                source = (executables.get(Path(running[1]).resolve()) if running
                          else doctest_sources.get(doctests[1]))
                if source is None:
                    raise RuntimeError(f"Unrecognized Cargo test target: {line}")
                name = f"{source} (doc)" if doctests else source
                suite = xml.SubElement(report, "testsuite", name=name, file=source)
            elif suite is not None and (test := TEST.fullmatch(line)):
                case = xml.SubElement(
                    suite, "testcase", name=test[1], classname=suite.attrib["name"],
                    file=suite.attrib["file"],
                )
                if test[2] == "FAILED":
                    xml.SubElement(case, "failure", message="See the Cargo log for test details.")
                elif test[2] == "ignored":
                    xml.SubElement(case, "skipped")
        return process.wait()


def run(targets, destination):
    selected = {line.strip() for line in sys.stdin if line.strip()}
    doctest_sources = doc_targets(targets)
    binaries = discover()
    all_sources = binaries.keys()
    if not selected or selected - all_sources:
        raise SystemExit("CircleCI must pass the paths of the registered Cargo test targets.")
    report = xml.Element("testsuites")
    status = 0
    skips = landlock_skips(selected)
    skip_flags = [flag for cases in skips.values() for case in cases for flag in ("--skip", case)]
    if skips:
        print(f"Landlock ABI 10 is unavailable. {sum(map(len, skips.values()))} tests skipped.", flush=True)
    cargo = ["cargo", "test", "--locked", "--no-fail-fast", "--message-format=json"]
    if selected == all_sources:
        status = collect([*cargo, "--workspace", "--", *skip_flags], doctest_sources, report)
    else:
        # Run the subset with the workspace-built test harnesses to keep the same Cargo features.
        for source in sorted(selected):
            binary, directory = binaries[source]
            result = collect([binary, *skip_flags], doctest_sources, report, source, directory)
            status = result or status
    for source, cases in skips.items():
        suite = xml.SubElement(report, "testsuite", name=source, file=source)
        for name in cases:
            case = xml.SubElement(suite, "testcase", name=name, classname=source, file=source)
            xml.SubElement(case, "skipped", message="The Nonius sandbox requires Landlock ABI 10.")
    for suite in list(report):
        if len(suite) == 0:
            report.remove(suite)
            continue
        suite.set("tests", str(len(suite)))
        suite.set("failures", str(len(suite.findall("testcase/failure"))))
        suite.set("skipped", str(len(suite.findall("testcase/skipped"))))
    destination.parent.mkdir(parents=True, exist_ok=True)
    xml.ElementTree(report).write(destination, encoding="utf-8", xml_declaration=True)
    return status


if __name__ == "__main__":
    if sys.argv[1] == "discover":
        print(*sorted(discover()), sep="\n")
    else:
        sys.exit(run(workspace_targets(), Path(sys.argv[2])))
