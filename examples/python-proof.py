"""Run named Python cases in a proof snapshot. Pass pytest or unittest and test directories."""

import ast
import json
import os
from pathlib import Path
import sys
import traceback
import unittest


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def in_test_method(tb):
    return any(frame.f_code.co_name == "_callTestMethod" for frame, _ in traceback.walk_tb(tb))


class UnitResult(unittest.TestResult):
    def __init__(self):
        super().__init__()
        self.passed = []
        self.failed = []

    def addSuccess(self, test):
        self.passed.append(test.id())

    def addFailure(self, test, err):
        if issubclass(err[0], AssertionError) and in_test_method(err[2]):
            self.failed.append(test.id())
        else:
            self.addError(test, err)


def unittest_ids(suite):
    for case in suite:
        if isinstance(case, unittest.TestSuite):
            yield from unittest_ids(case)
        else:
            yield case.id()


def check_unittest_collection(root, suite):
    # Discovery can skip a nested test module without reporting a collection error.
    collected = set(unittest_ids(suite))
    functions = (ast.FunctionDef, ast.AsyncFunctionDef)
    for path in sorted(root.rglob("*.py")):
        if not (path.name.startswith("test") or path.name.endswith("_test.py")):
            continue
        module = ".".join(path.relative_to(root).with_suffix("").parts)
        for node in ast.parse(path.read_bytes(), filename=str(path)).body:
            if isinstance(node, functions) and node.name.startswith("test_"):
                raise RuntimeError(f"unittest cannot run {path}::{node.name}. Use pytest.")
            if isinstance(node, ast.ClassDef):
                for method in node.body:
                    if isinstance(method, functions) and method.name.startswith("test_"):
                        name = f"{module}.{node.name}.{method.name}"
                        require(name in collected, f"unittest did not discover {name} in {path}")


def run_unittest(roots):
    suite = unittest.TestSuite()
    for root in roots:
        found = unittest.TestLoader().discover(root)
        require(found.countTestCases(), f"No unittest cases in {root}")
        check_unittest_collection(Path(root), found)
        suite.addTests(found)
    count = suite.countTestCases()
    result = UnitResult()
    suite.run(result)
    require(not result.errors, "unittest discovery, setup or runtime error")
    require(not result.skipped and not result.expectedFailures and not result.unexpectedSuccesses,
            "Skipped or expected-failure unittest case")
    require(count == result.testsRun == len(result.passed) + len(result.failed),
            "Missing or incomplete unittest results")
    return result.passed, result.failed


def run_pytest(roots):
    import pytest

    class Results:
        def __init__(self):
            self.selected = []
            self.passed = []
            self.failed = []
            self.incomplete = []

        def pytest_collection_finish(self, session):
            self.selected = [item.nodeid for item in session.items]
            parents = {parent for item in session.items for parent in item.path.resolve().parents}
            self.incomplete.extend(root for root in roots if Path(root).resolve() not in parents)

        def pytest_deselected(self, items):
            self.incomplete.extend(item.nodeid for item in items)

        def pytest_collectreport(self, report):
            if not report.passed:
                self.incomplete.append(report.nodeid)

        @pytest.hookimpl(hookwrapper=True)
        def pytest_runtest_makereport(self, item, call):
            report = (yield).get_result()
            if report.skipped or hasattr(report, "wasxfail"):
                self.incomplete.append(item.nodeid)
            elif call.when != "call":
                if not report.passed:
                    self.incomplete.append(item.nodeid)
            elif report.passed and call.excinfo is None:
                self.passed.append(item.nodeid)
            elif (report.failed and call.excinfo is not None
                  and isinstance(call.excinfo.value, AssertionError)
                  and (not isinstance(item.instance, unittest.TestCase)
                       or in_test_method(call.excinfo.value.__traceback__))):
                self.failed.append(item.nodeid)
            else:
                self.incomplete.append(item.nodeid)

    result = Results()
    status = pytest.main(["-p", "no:cacheprovider", *roots], plugins=[result])
    require(not result.incomplete, f"Incomplete pytest cases: {result.incomplete[:3]}")
    require(status == int(bool(result.failed)), f"Unexpected pytest exit {status}")
    require(sorted(result.selected) == sorted(result.passed + result.failed),
            "Missing or incomplete pytest results")
    return result.passed, result.failed


def run():
    require(__debug__, "Python assertions are disabled")
    runners = {"pytest": run_pytest, "unittest": run_unittest}
    runner, *roots = sys.argv[1:]
    require(runner in runners and roots, "Expected pytest or unittest and test directories")
    require(all(Path(root).is_dir() for root in roots), "Missing test directory")
    require(len(set(map(os.path.realpath, roots))) == len(roots), "Repeated test directory")
    if Path("src").is_dir():
        sys.path.insert(0, str(Path("src").resolve()))
    passed, failed = runners[runner](roots)
    names = passed + failed
    require(names and all(name.strip() for name in names) and len(names) == len(set(names)),
            "Expected unique nonempty test IDs")
    return {"passed": sorted(passed), "failed": sorted(failed)}


if __name__ == "__main__":
    # Reserve the original stdout for the report, including when tests write to fd 1.
    with os.fdopen(os.dup(1), "w", encoding="utf-8") as output:
        with open(os.devnull, "w") as sink:
            os.dup2(sink.fileno(), 1)
        try:
            report = run()
        except BaseException as error:
            print(f"Python proof incomplete: {error}", file=sys.stderr)
            sys.exit(2)
        print(json.dumps(report), file=output)
        sys.exit(int(bool(report["failed"])))
