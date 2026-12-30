#!/usr/bin/env python3
"""Run the fixtures of the Rector test suites through rustor, with the config of their test.

Usage: scripts/compare_fixtures.py [--update] [--diff TEXT] <rustor-binary> <rector-repository>...

Fails on a fixture that differs and is not in scripts/fixture-differences.txt, and on a listed one that matches now.
--update rewrites the list, --diff prints the diffs of the fixtures whose path contains TEXT.
"""

import argparse
import difflib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

DIFFERENCES = Path(__file__).with_name("fixture-differences.txt")
PACKAGE_CONSTRAINTS = Path(__file__).with_name("rector-package-constraints.txt")
# the copies of the Rector sets that configure rules by the installed package versions
CONFIGURING_SETS = Path(__file__).with_name("rector-sets")
SET_PACKAGE = re.compile(r"\], '([\w.-]+/[\w.-]+)', '")
# the version Rector tests run with, unless their config sets one
COMPOSER_JSON = '{"require": {"php": "^8.5"}}'
FIXTURE_DIRECTORY = re.compile(r"yieldFilesFromDirectory\(\s*__DIR__\s*\.\s*'/([^']+)'")
CONFIG_FILE = re.compile(r"function provideConfigFilePath\(\).*?return __DIR__\s*\.\s*'/([^']+)'", re.S)
COMPOSER_JSON_FILE = re.compile(r"function provideComposerJsonFilePath\(\).*?return __DIR__\s*\.\s*'/([^']+)'", re.S)
SETS = re.compile(r"SetList::|withComposerBased|withAttributesSets|withPreparedSets|/config/sets/")
SET_FILE = re.compile(r"__DIR__\s*\.\s*'(/[^']*/config/sets/[^']+)'")
# a Symfony container dump the config reads, e.g. `__DIR__ . '/../xml/services.xml'`
CONTAINER_XML = re.compile(r"__DIR__\s*\.\s*'/([^']+\.xml)'")
# a path into the test directory a skip names, e.g. `__DIR__ . '/../Fixture'`: the project's src stands for it
TEST_DIRECTORY_PATH = re.compile(r"__DIR__\s*\.\s*'/\.\./(Fixture[^']*)'")
# packages a required one installs too, with the lowest version its lowest version requires
DEPENDENCIES = {"symfony/dependency-injection": {"symfony/service-contracts": "2.5"}}
CLASS_LIKE = re.compile(r"^\s*((final|abstract|readonly)\s+)*(class|interface|trait|enum)\s+\w+", re.M)


def find_fixtures(repository):
    """Yields each fixture with its config, the composer.json and the directory of its test, and what its repository
    gives every test: the autoloaded files, the required package versions, the class map and the PSR-4 prefixes."""
    composer = json.loads((repository / "composer.json").read_text()) if (repository / "composer.json").is_file() else {}
    required = required_versions(composer)
    class_map = classmap(repository, composer)
    psr4 = psr4_prefixes(repository, composer)
    autoloaded = {
        (repository / file).resolve()
        for section in ("autoload", "autoload-dev")
        for file in composer.get(section, {}).get("files", [])
    }
    for tests in ("rules-tests", "tests"):
        for test in sorted((repository / tests).rglob("*Test.php")):
            code = test.read_text(errors="replace")
            config = CONFIG_FILE.search(code)
            if config is None or not (test.parent / config[1]).is_file():
                continue
            composer_json = COMPOSER_JSON_FILE.search(code)
            composer_json = test.parent / composer_json[1] if composer_json is not None else None
            for directory in FIXTURE_DIRECTORY.findall(code):
                for fixture in sorted((test.parent / directory).rglob("*.php.inc")):
                    yield (
                        fixture,
                        test.parent / config[1],
                        composer_json,
                        test.parent,
                        autoloaded,
                        required,
                        class_map,
                        psr4,
                    )


def classmap(repository, composer):
    """Composer's autoload_classmap.php of the classes the repository autoloads by class map, like its stubs."""
    entries = []
    for section in ("autoload", "autoload-dev"):
        for path in composer.get(section, {}).get("classmap", []):
            path = repository / path
            for file in sorted(path.rglob("*.php")) if path.is_dir() else [path] if path.is_file() else []:
                code = file.read_text(errors="replace")
                namespace = re.search(r"^namespace\s+([\w\\]+)", code, re.M)
                for class_like in CLASS_LIKE.finditer(code):
                    name = class_like[0].split()[-1]
                    name = f"{namespace[1]}\\{name}" if namespace is not None else name
                    entries.append(f"    '{name.replace(chr(92), chr(92) * 2)}' => '{file}',\n")
    return "<?php\n\nreturn array(\n" + "".join(entries) + ");\n"


def psr4_prefixes(repository, composer):
    """Composer's autoload_psr4.php of the classes of the repository and of the rector-src next to it, which every
    Rector test autoloads."""
    prefixes = {}
    for root, autoload in ((repository, composer.get("autoload", {})), rector_src_autoload(repository)):
        for prefix, paths in autoload.get("psr-4", {}).items():
            paths = [paths] if isinstance(paths, str) else paths
            prefixes.setdefault(prefix, []).extend(str(root / path) for path in paths)
    entries = []
    for prefix, paths in sorted(prefixes.items()):
        directories = ", ".join(f"'{path}'" for path in paths)
        entries.append(f"    '{prefix.replace(chr(92), chr(92) * 2)}' => array({directories}),\n")
    return "<?php\n\nreturn array(\n" + "".join(entries) + ");\n"


def rector_src_autoload(repository):
    """The rector-src clone next to another repository, with the autoload section of its composer.json."""
    rector_src = repository.parent / "rector-src"
    if repository.name == "rector-src" or not (rector_src / "composer.json").is_file():
        return rector_src, {}
    return rector_src, json.loads((rector_src / "composer.json").read_text()).get("autoload", {})


def is_autoloaded(file, autoloaded):
    """Whether Rector's test sees the Source file: a class-like loads by its name, functions only from Composer's files."""
    return CLASS_LIKE.search(file.read_text(errors="replace")) is not None or file.resolve() in autoloaded


def read_package_versions():
    """The lowest version of each package the rules bound to packages need."""
    versions = {}
    for line in PACKAGE_CONSTRAINTS.read_text().splitlines():
        if not line.startswith("#"):
            rule, package, constraint = line.split(maxsplit=2)
            versions.setdefault(rule, []).append((package, re.search(r"(?:>=|\^)(\S+)", constraint)[1]))
    return versions


PACKAGE_VERSIONS = read_package_versions()


def required_versions(composer):
    """The lowest version of each package the repository requires that a rule or the configuration of a set is bound
    to, as its tests install it."""
    bound = {package for bindings in PACKAGE_VERSIONS.values() for package, _ in bindings}
    for set_file in CONFIGURING_SETS.glob("*.php"):
        bound.update(SET_PACKAGE.findall(set_file.read_text()))
    versions = {}
    for section in ("require", "require-dev"):
        for package, constraint in composer.get(section, {}).items():
            version = re.search(r"\d+(\.\d+)*", constraint)
            if package in bound and version is not None:
                versions[package] = version[0]
            for dependency, dependency_version in DEPENDENCIES.get(package, {}).items():
                versions.setdefault(dependency, dependency_version)
    return versions


def installed_json(config, composer_json, required):
    """The vendor/composer/installed.json: the lowest versions the composer.json of the test requires, as Rector reads
    them, else versions letting every rule of the config run.

    A config with sets gets the packages the repository requires, as its rules are bound to the installed versions."""
    if composer_json is not None:
        packages = {}
        composer = json.loads(composer_json.read_text())
        for section in ("require", "require-dev"):
            for package, constraint in composer.get(section, {}).items():
                if "/" in package and (version := lowest_version(constraint)) is not None:
                    packages[package] = version
    else:
        code = config.read_text()
        packages = dict(required) if SETS.search(code) else {}
        for rule in re.findall(r"(\w+Rector)::class", code):
            for package, version in PACKAGE_VERSIONS.get(rule, []):
                packages[package] = max(packages.get(package, "0"), version, key=version_key)
    normalized = {name: ".".join((version.split(".") + ["0"] * 3)[:4]) for name, version in packages.items()}
    return json.dumps(
        {"packages": [{"name": name, "version_normalized": version} for name, version in normalized.items()]}
    )


def lowest_version(constraint):
    """The lowest version of a constraint like `^6.4 || ^7.0` or `>=7.1 <8.0`, None for one of any version."""
    versions = []
    for alternative in re.split(r"\s*\|\|?\s*", constraint.strip()):
        bound = re.match(r"(?:\^|~|>=|==?|v)?(\d+(?:\.\d+)*)", alternative)
        if bound is None:
            return None
        versions.append(bound[1])
    return min(versions, key=version_key) if versions else None


def version_key(version):
    return [int(part) for part in version.split(".")]


def normalize(code):
    return code.replace("\r\n", "\n").strip().removesuffix("?>").strip()


def compare(binary, fixture, config, composer_json, test_directory, autoloaded, required, class_map, psr4):
    """Returns None when rustor prints what Rector does, else the diff or the error."""
    parts = re.split(r"\n-----\r?\n", fixture.read_bytes().decode("utf-8", "surrogateescape"))
    source = parts[0]
    expected = parts[1] if len(parts) > 1 and parts[1].strip() else source

    with tempfile.TemporaryDirectory(prefix="rustor-fixture-") as name:
        # one level down, so the files next to the config directory land in the temporary directory too
        project = Path(name) / "project"
        project.mkdir()
        (project / "composer.json").write_text(COMPOSER_JSON)
        config_code = config.read_text()
        # a set file is loaded from the Rector repository, as in Rector's test
        rector_php = SET_FILE.sub(lambda match: repr(os.path.normpath(f"{config.parent}{match[1]}")), config_code)
        if config.parent.parent == test_directory:
            rector_php = TEST_DIRECTORY_PATH.sub(lambda match: f"__DIR__ . '/src/{match[1]}'", rector_php)
        (project / "rector.php").write_text(rector_php)
        for path in CONTAINER_XML.findall(config_code):
            if (config.parent / path).is_file():
                (project / path).resolve().parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(config.parent / path, (project / path).resolve())
        installed = project / "vendor/composer/installed.json"
        installed.parent.mkdir(parents=True)
        installed.write_text(installed_json(config, composer_json, required))
        (installed.parent / "autoload_classmap.php").write_text(class_map)
        (installed.parent / "autoload_psr4.php").write_text(psr4)
        if (test_directory / "Source").is_dir():
            shutil.copytree(
                test_directory / "Source",
                project / "src/Source",
                ignore=lambda directory, names: [
                    name for name in names if name.endswith(".php") and not is_autoloaded(Path(directory, name), autoloaded)
                ],
            )
        # in its fixture directory, as Rector's test writes the input file next to the fixture and skip patterns
        # like */Fixture/skip_* match
        directory = Path(fixture.parent.name)
        if fixture.is_relative_to(test_directory):
            directory = fixture.parent.relative_to(test_directory)
        file = project / "src" / directory / fixture.name.removesuffix(".inc")
        file.parent.mkdir(parents=True, exist_ok=True)
        # the classes next to the fixtures, which Rector's test autoloads
        for sibling in fixture.parent.glob("*.php"):
            if is_autoloaded(sibling, autoloaded):
                shutil.copy(sibling, file.parent / sibling.name)
        file.write_bytes(source.encode("utf-8", "surrogateescape"))

        try:
            result = subprocess.run(
                [binary, "run", "src"], cwd=project, capture_output=True, text=True, errors="replace", timeout=60
            )
        except subprocess.TimeoutExpired:
            return "timeout"
        if result.returncode != 0:
            return (result.stderr or result.stdout).strip()[-300:]
        printed = file.read_bytes().decode("utf-8", "surrogateescape")

    if normalize(printed) == normalize(expected):
        return None
    diff = difflib.unified_diff(
        normalize(expected).splitlines(), normalize(printed).splitlines(), "rector", "rustor", lineterm=""
    )
    return "\n".join(diff).encode("utf-8", "replace").decode()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--update", action="store_true")
    parser.add_argument("--diff")
    parser.add_argument("binary", type=Path)
    parser.add_argument("repositories", type=Path, nargs="+")
    arguments = parser.parse_args()
    binary = arguments.binary.resolve()

    jobs = {}
    for repository in arguments.repositories:
        repository = repository.resolve()
        for job in find_fixtures(repository):
            jobs[f"{repository.name}/{job[0].relative_to(repository)}"] = job
    if not jobs:
        sys.exit("no fixtures found")

    with ThreadPoolExecutor(os.cpu_count()) as executor:
        results = dict(zip(jobs, executor.map(lambda job: compare(binary, *job), jobs.values())))
    differences = {path: diff for path, diff in results.items() if diff is not None}
    print(f"{len(jobs)} fixtures, {len(jobs) - len(differences)} match, {len(differences)} differ")

    if arguments.diff is not None:
        for path, diff in differences.items():
            if arguments.diff in path:
                print(f"\n{path}\n{diff}")
        return
    if arguments.update:
        DIFFERENCES.write_text("".join(f"{path}\n" for path in sorted(differences)))
        return

    known = set(DIFFERENCES.read_text().split())
    new = sorted(differences.keys() - known)
    matching = sorted(known - differences.keys())
    for path in new:
        print(f"\nnew difference: {path}\n{differences[path]}")
    for path in matching:
        print(f"\nmatches now or is gone, drop it from {DIFFERENCES.name}: {path}")
    if new or matching:
        sys.exit(1)


if __name__ == "__main__":
    main()
