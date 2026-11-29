"""Run with uv run --with pytest==9.0.2 --with pyhocon==0.3.63 --with pyparsing==3.3.2
--with tomli-w==1.2.0 pytest scripts/tests.
"""

import hashlib
import os
import runpy
import subprocess
import sys
import tomllib
from pathlib import Path
from typing import Any

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "convert-config.py"
MINIMAL_HOCON = 'contentDir = "/plainbase-converter-fixture/content"\n'
MINIMAL_TOML = {"contentDir": "/plainbase-converter-fixture/content"}

FULL_HOCON = """\
contentDir = "/plainbase-converter-fixture/content"
host = localhost
port = 8081
maxWriteBodyBytes = 8192
maxAssetBytes = 16384
git {
  enabled = true
  authorName = "Jane Operator"
  authorEmail = "operator@example.test"
}
auth {
  mode = proxy
  trustedProxy = ["127.0.0.1/32", "::1/128"]
  insecureHttp = false
  proxySecret = "dummy-test-secret-0123456789-0123456789"
  proxyIdentityHeader = X-Plainbase-Test-User
  mcpAllowedHosts = ["localhost"]
  mcpAllowedOrigins = ["https://localhost"]
  agentDirectCommit {
    globs = ["guides/**"]
    roots.zulu = ["notes/**"]
  }
}
storage {
  backend = local
  object {
    endpoint = "https://s3.example.test"
    bucket = sample
    region = us-east-1
    prefix = plainbase/files
    pathStyle = false
    pollSeconds = 30
  }
}
theme { light = paper.css, dark = ink.css }
roots {
  docs {
    backend = local
    path = "/plainbase-converter-fixture/docs"
    editable = true
    history = native
    displayName = "Café Guides"
    includes = ["guides/**", "how-to/**"]
    excludes = ["**/drafts/**"]
    folderLabels {
      "z.v1/Café" = "Café"
      "a.v1" = "Release notes"
    }
    discussionsEnabled = false
    removedRootOption = true
  }
  zulu {
    path = "/plainbase-converter-fixture/zulu"
    history = off
  }
}
local.enabled = true
unknownOperatorOption = 42
"""
FULL_TOML = {
    "contentDir": "/plainbase-converter-fixture/content",
    "host": "localhost",
    "port": 8081,
    "maxWriteBodyBytes": 8192,
    "maxAssetBytes": 16384,
    "git": {
        "enabled": True,
        "authorName": "Jane Operator",
        "authorEmail": "operator@example.test",
    },
    "auth": {
        "mode": "proxy",
        "trustedProxy": ["127.0.0.1/32", "::1/128"],
        "insecureHttp": False,
        "proxySecret": "dummy-test-secret-0123456789-0123456789",
        "proxyIdentityHeader": "X-Plainbase-Test-User",
        "mcpAllowedHosts": ["localhost"],
        "mcpAllowedOrigins": ["https://localhost"],
        "agentDirectCommit": {"globs": ["guides/**"], "roots": {"zulu": ["notes/**"]}},
    },
    "storage": {
        "backend": "local",
        "object": {
            "endpoint": "https://s3.example.test",
            "bucket": "sample",
            "region": "us-east-1",
            "prefix": "plainbase/files",
            "pathStyle": False,
            "pollSeconds": 30,
        },
    },
    "theme": {"light": "paper.css", "dark": "ink.css"},
    "roots": {
        "docs": {
            "backend": "local",
            "path": "/plainbase-converter-fixture/docs",
            "editable": True,
            "history": "native",
            "displayName": "Café Guides",
            "includes": ["guides/**", "how-to/**"],
            "excludes": ["**/drafts/**"],
            "folderLabels": {"a.v1": "Release notes", "z.v1/Café": "Café"},
            "discussionsEnabled": False,
        },
        "zulu": {"path": "/plainbase-converter-fixture/zulu", "history": "off"},
    },
}

MULTI_ROOT_HOCON = """\
roots {
  "zephyr" {
    backend = local
    path = "/plainbase-converter-fixture/zephyr"
    editable = false
    history = off
    discussionsEnabled = false
  }
  "archive" {
    path = "/plainbase-converter-fixture/archive"
    editable = true
    displayName = "Archive"
    includes = []
  }
  "lower" {
    path = "/plainbase-converter-fixture/lower"
    excludes = ["private/**"]
    folderLabels {
      "版本" = "Versions"
      "a.v1" = "Notes"
    }
  }
}
"""
MULTI_ROOT_TOML = {
    "roots": {
        "zephyr": {
            "backend": "local",
            "path": "/plainbase-converter-fixture/zephyr",
            "editable": False,
            "history": "off",
            "discussionsEnabled": False,
        },
        "archive": {
            "path": "/plainbase-converter-fixture/archive",
            "editable": True,
            "displayName": "Archive",
            "includes": [],
        },
        "lower": {
            "path": "/plainbase-converter-fixture/lower",
            "excludes": ["private/**"],
            "folderLabels": {"a.v1": "Notes", "版本": "Versions"},
        },
    },
}

SAME_FILE_HOCON = '''\
paths.content = "/plainbase-converter-fixture/content"
contentDir = ${paths.content}
paths.host = localhost
host = ${?paths.host}
# include "comment.conf"
git.authorName = "literal ${?UNSET}, include, # and //"
git.authorEmail = """a
include "not-a-directive"
${VARIABLE}"""
'''

DUPLICATES_HOCON = """\
port = 9000
git { enabled = true, authorName = First }
port = 8081
git { authorName = Last, authorEmail = "operator@example.test" }
auth = { agentDirectCommit { globs = ["guides/**"] } }
auth = { agentDirectCommit { roots.zulu = ["notes/**"] } }
roots.docs { path = "/docs" }
roots.zulu { path = "/zulu" }
roots.docs { history = auto }
"""


def write(directory: Path, name: str, content: str) -> None:
    (directory / name).write_text(content, encoding="utf-8")


def read_toml(directory: Path, name: str) -> dict[str, Any]:
    return tomllib.loads((directory / name).read_text(encoding="utf-8"))


def directory_hashes(directory: Path) -> dict[str, str]:
    snapshot = {}
    for entry in sorted(directory.rglob("*")):
        name = entry.relative_to(directory).as_posix()
        if entry.is_symlink():
            snapshot[name] = f"link:{entry.readlink()}"
        elif entry.is_dir():
            snapshot[name] = "directory"
        else:
            snapshot[name] = hashlib.sha256(entry.read_bytes()).hexdigest()
    return snapshot


def run_converter(directory: Path, *arguments: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), str(directory), *arguments],
        cwd=directory,
        capture_output=True,
        text=True,
        check=False,
    )


def test_minimal_operator_config(tmp_path: Path) -> None:
    write(tmp_path, "plainbase.conf", MINIMAL_HOCON)
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    assert read_toml(tmp_path, "plainbase.toml") == MINIMAL_TOML
    after = directory_hashes(tmp_path)
    assert set(after) == {*before, "plainbase.toml"}
    assert after["plainbase.conf"] == before["plainbase.conf"]


def test_full_operator_config(tmp_path: Path) -> None:
    write(tmp_path, "plainbase.conf", FULL_HOCON)

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    parsed = read_toml(tmp_path, "plainbase.toml")
    assert parsed == FULL_TOML
    assert list(parsed["roots"]) == ["docs", "zulu"]
    assert list(parsed["roots"]["docs"]["folderLabels"]) == ["a.v1", "z.v1/Café"]


def test_managed_root_rank_and_backup_bytes(tmp_path: Path) -> None:
    write(tmp_path, "roots.conf", MULTI_ROOT_HOCON)
    write(tmp_path, "roots.conf.bak", 'include required("old-and-missing.conf")\n')
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    parsed = read_toml(tmp_path, "roots.toml")
    assert parsed == MULTI_ROOT_TOML
    assert list(parsed["roots"]) == ["zephyr", "archive", "lower"]
    after = directory_hashes(tmp_path)
    assert set(after) == {*before, "roots.toml"}
    assert {name: after[name] for name in before} == before


def test_same_file_substitution_and_literal_syntax(tmp_path: Path) -> None:
    write(tmp_path, "plainbase.conf", SAME_FILE_HOCON)

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    assert read_toml(tmp_path, "plainbase.toml") == {
        **MINIMAL_TOML,
        "host": "localhost",
        "git": {
            "authorName": "literal ${?UNSET}, include, # and //",
            "authorEmail": 'a\ninclude "not-a-directive"\n${VARIABLE}',
        },
    }


def test_duplicate_keys_and_merged_objects(tmp_path: Path) -> None:
    write(tmp_path, "plainbase.conf", DUPLICATES_HOCON)

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    parsed = read_toml(tmp_path, "plainbase.toml")
    assert parsed == {
        "port": 8081,
        "git": {
            "enabled": True,
            "authorName": "Last",
            "authorEmail": "operator@example.test",
        },
        "auth": {
            "agentDirectCommit": {
                "globs": ["guides/**"],
                "roots": {"zulu": ["notes/**"]},
            }
        },
        "roots": {
            "docs": {"path": "/docs", "history": "auto"},
            "zulu": {"path": "/zulu"},
        },
    }
    assert list(parsed["roots"]) == ["docs", "zulu"]


def test_kotlin_root_rank_breaks_origin_line_ties_by_name(tmp_path: Path) -> None:
    write(
        tmp_path,
        "roots.conf",
        'roots { zulu { path = "/zulu" }, archive { path = "/archive" } }\n'
        'roots.later.path = "/later"\n',
    )

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    assert list(read_toml(tmp_path, "roots.toml")["roots"]) == [
        "archive",
        "zulu",
        "later",
    ]


def test_assigned_root_objects_keep_only_their_contributing_origins(
    tmp_path: Path,
) -> None:
    write(
        tmp_path,
        "roots.conf",
        'roots = { zulu = { path = "/old" } }\n'
        'roots.archive.path = "/archive"\n'
        'roots.zulu = { path = "/new" }\n',
    )

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    roots = read_toml(tmp_path, "roots.toml")["roots"]
    assert list(roots) == ["archive", "zulu"]
    assert roots["zulu"]["path"] == "/new"


def test_concatenated_root_objects_use_the_earlier_contributing_origin(
    tmp_path: Path,
) -> None:
    write(
        tmp_path,
        "roots.conf",
        'roots.zulu = { path = "/zulu" } { editable = true }\n'
        'roots.archive { path = "/archive" }\n',
    )

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    roots = read_toml(tmp_path, "roots.toml")["roots"]
    assert list(roots) == ["zulu", "archive"]
    assert roots["zulu"] == {"path": "/zulu", "editable": True}


@pytest.mark.parametrize(
    ("filename", "source", "line"),
    [
        (
            "plainbase.conf",
            "defaults.mcpAllowedHosts = [oldhost]\n"
            "auth = ${defaults} { mcpAllowedHosts += workstation }\n",
            2,
        ),
        (
            "roots.conf",
            "roots.zulu = ${defaults} {}\n"
            "roots.archive.path = /archive\n"
            "defaults.path = /docs\n",
            1,
        ),
        ("plainbase.conf", "hosts = [oldhost]\nauth.mcpAllowedHosts = ${hosts}\n", 2),
        ("plainbase.conf", "hosts = [oldhost]\nauth.mcpAllowedHosts = ${?hosts}\n", 2),
    ],
    ids=["object-append", "root-origin", "list", "optional-list"],
)
def test_refuses_object_and_list_substitutions(
    tmp_path: Path, filename: str, source: str, line: int
) -> None:
    write(tmp_path, filename, source)
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode == 1
    assert (
        f"{filename}:{line}: object and list substitutions are not converted"
        in result.stderr
    )
    assert "inline the values" in result.stderr
    assert directory_hashes(tmp_path) == before


def test_scalar_replaced_by_object_and_escaped_unicode(tmp_path: Path) -> None:
    write(
        tmp_path,
        "plainbase.conf",
        "git = false\n"
        'git { enabled = true, authorName = "Caf\\u00e9" }\n'
        'roots.docs { path = "/docs", folderLabels { "a.\\u6771" = "East" } }\n',
    )

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    parsed = read_toml(tmp_path, "plainbase.toml")
    assert parsed["git"] == {"enabled": True, "authorName": "Café"}
    assert parsed["roots"]["docs"]["folderLabels"] == {"a.東": "East"}


def test_legacy_scalar_values_are_written_using_native_toml_types(
    tmp_path: Path,
) -> None:
    write(
        tmp_path,
        "plainbase.conf",
        'port = "8081"\ngit.enabled = 1\nauth.insecureHttp = " FALSE "\n',
    )

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    parsed = read_toml(tmp_path, "plainbase.toml")
    assert type(parsed["port"]) is int
    assert parsed["port"] == 8081
    assert parsed["git"]["enabled"] is True
    assert parsed["auth"]["insecureHttp"] is False


def test_dry_run_prints_both_outputs_without_writing(tmp_path: Path) -> None:
    write(tmp_path, "plainbase.conf", MINIMAL_HOCON)
    write(tmp_path, "roots.conf", MULTI_ROOT_HOCON)
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path, "--dry-run")

    assert result.returncode == 0, result.stderr
    operator_output, separator, managed_output = result.stdout.partition(
        "# roots.toml\n"
    )
    assert separator
    assert operator_output.startswith("# plainbase.toml\n")
    assert tomllib.loads(operator_output) == MINIMAL_TOML
    assert tomllib.loads(managed_output) == MULTI_ROOT_TOML
    assert directory_hashes(tmp_path) == before


@pytest.mark.parametrize(
    "existing", ["plainbase.toml", "roots.toml", "both", "dangling"]
)
def test_refuses_existing_destination(tmp_path: Path, existing: str) -> None:
    write(tmp_path, "plainbase.conf", MINIMAL_HOCON)
    write(tmp_path, "roots.conf", MULTI_ROOT_HOCON)
    targets = ("plainbase.toml", "roots.toml") if existing == "both" else (existing,)
    if existing == "dangling":
        targets = ("roots.toml",)
        (tmp_path / "roots.toml").symlink_to("missing.toml")
    else:
        for target in targets:
            write(tmp_path, target, "# existing TOML\n")
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode != 0
    for target in targets:
        assert target in result.stderr
    assert directory_hashes(tmp_path) == before


@pytest.mark.parametrize(
    ("unsafe", "diagnostic"),
    [
        ('include "included.conf"', "include"),
        ('include required(file("included.conf"))', "include"),
        ('include url("https://example.test/included.conf")', "include"),
        ('roots.extra { include "included.conf" }', "include"),
        ("host = ${?CONVERTER_TEST_UNSET}", "CONVERTER_TEST_UNSET"),
        ("host = ${CONVERTER_TEST_HOST}", "CONVERTER_TEST_HOST"),
    ],
)
def test_refuses_include_and_environment_without_leaving_partial_output(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, unsafe: str, diagnostic: str
) -> None:
    monkeypatch.setenv("CONVERTER_TEST_HOST", "do-not-copy-environment-value")
    monkeypatch.delenv("CONVERTER_TEST_UNSET", raising=False)
    write(tmp_path, "plainbase.conf", FULL_HOCON)
    write(tmp_path, "roots.conf", f"roots {{}}\n{unsafe}\n")
    write(tmp_path, "included.conf", "this must not be read")
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode != 0
    assert "roots.conf:2" in result.stderr
    assert diagnostic in result.stderr
    assert "do-not-copy-environment-value" not in result.stderr
    assert directory_hashes(tmp_path) == before


def test_refusal_names_all_unsafe_directive_lines(tmp_path: Path) -> None:
    write(
        tmp_path,
        "plainbase.conf",
        'include "missing.conf"\nhost = ${?CONVERTER_TEST_FIRST}\ninclude file("missing-second.conf")\n',
    )
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode != 0
    assert all(f"plainbase.conf:{line}" in result.stderr for line in (1, 2, 3))
    assert directory_hashes(tmp_path) == before


def test_missing_live_managed_file_with_backup_refuses(tmp_path: Path) -> None:
    write(tmp_path, "plainbase.conf", MINIMAL_HOCON)
    write(tmp_path, "roots.conf.bak", MULTI_ROOT_HOCON)
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode != 0
    assert "roots.conf.bak" in result.stderr
    assert "restore" in result.stderr.lower()
    assert directory_hashes(tmp_path) == before


def test_scientific_port_and_case_sensitive_literals(tmp_path: Path) -> None:
    write(
        tmp_path,
        "plainbase.conf",
        "port = 8e3\nhost = FaLsE\ngit.enabled = TRUE\ngit.authorName = True\n"
        "git.authorEmail = NULL\nauth.insecureHttp = FALSE\n",
    )

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    parsed = read_toml(tmp_path, "plainbase.toml")
    assert type(parsed["port"]) is int
    assert parsed == {
        "port": 8000,
        "host": "FaLsE",
        "git": {"enabled": True, "authorName": "True", "authorEmail": "NULL"},
        "auth": {"insecureHttp": False},
    }


@pytest.mark.parametrize(
    "assignment",
    [
        'roots.extra.folderLabels."a.v1" = "Dotted literal"',
        '"roots".extra.path = "/extra"',
    ],
)
def test_refuses_dotted_keys_with_quoted_components(
    tmp_path: Path, assignment: str
) -> None:
    write(tmp_path, "plainbase.conf", MINIMAL_HOCON + assignment + "\n")
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode != 0
    assert "plainbase.conf:2:" in result.stderr
    assert "quoted components in dotted HOCON keys" in result.stderr
    assert "object block with a quoted key" in result.stderr
    assert "Traceback" not in result.stderr
    assert result.stdout == ""
    assert directory_hashes(tmp_path) == before


@pytest.mark.parametrize(
    ("assignment", "reason"),
    [
        ('git { authorName = "recognizable-secret', "Expected '}'"),
        ('host = prefix. "recognizable-secret', "Expected end of text"),
        ('host = "recognizable-secret\\q"', "Invalid \\escape"),
        (
            'roots.extra.folderLabels { "recognizable-secret\\q" = "Label" }',
            "Invalid \\escape",
        ),
        ('host = { value = 1 } recognizable-secret', "incompatible HOCON value types"),
    ],
)
def test_parse_errors_report_original_line_without_echoing_values(
    tmp_path: Path, assignment: str, reason: str
) -> None:
    write(tmp_path, "plainbase.conf", MINIMAL_HOCON + assignment + "\n")
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode != 0
    assert "plainbase.conf:2:" in result.stderr
    assert reason in result.stderr
    assert "recognizable-secret" not in result.stderr
    assert "Traceback" not in result.stderr
    assert result.stdout == ""
    assert directory_hashes(tmp_path) == before


def test_unresolved_nested_substitution_points_to_the_failing_line(
    tmp_path: Path,
) -> None:
    write(
        tmp_path,
        "plainbase.conf",
        'paths.root = "/docs"\ncontentDir = ${paths.root}\n'
        'host = ${paths."recognizable-secret (line: 91, col: 1), marker"}\n',
    )
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode != 0
    assert "plainbase.conf:3:" in result.stderr
    assert "no resolvable same-file value" in result.stderr
    assert "recognizable-secret" not in result.stderr
    assert "Traceback" not in result.stderr
    assert result.stdout == ""
    assert directory_hashes(tmp_path) == before


def test_refuses_a_quoted_key_pyhocon_cannot_decode(tmp_path: Path) -> None:
    write(
        tmp_path,
        "plainbase.conf",
        MINIMAL_HOCON + 'roots.extra.folderLabels { "a\\/b" = "Label" }\n',
    )
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode != 0
    assert "plainbase.conf:2:" in result.stderr
    assert "escaped quoted HOCON key" in result.stderr
    assert "a\\/b" not in result.stderr
    assert "Traceback" not in result.stderr
    assert result.stdout == ""
    assert directory_hashes(tmp_path) == before


OVERRIDDEN_ROOT_RANK_HOCON = """\
roots.zulu {
  path = "/old"
  editable = true
}
roots.archive { path = "/archive" }
roots.zulu.path = "/zulu"
roots.zulu.editable = false
"""
NUMERIC_TEXT_HOCON = """\
contentDir = 0017
auth.mcpAllowedHosts = [0080, 3e2, false]
number = -0003
git.authorName = id-${number}
"""
COMMENTS_HOCON = """\
contentDir = /srv/docs// active tree
host = localhost# loopback
git.authorName = "https://example.test/#literal" // comment
"""
UNQUOTED_TEXT_HOCON = """\
contentDir = true-crime
auth.proxySecret = true-false-null-WiThCase
git.authorName = false  null "quoted"   0017
"""
APPEND_ABSENT_HOCON = 'auth.mcpAllowedHosts += "workstation"\n'
APPEND_EXISTING_HOCON = """\
auth.mcpAllowedHosts = [first]
auth {
  mcpAllowedHosts += "workstation"
}
auth.mcpAllowedHosts += 0017
"""
APPEND_NESTED_LIST_HOCON = 'auth.mcpAllowedHosts += ["workstation"]\n'
APPEND_SCALAR_HOCON = "auth.mcpAllowedHosts = first\nauth.mcpAllowedHosts += second\n"
APPEND_CONCATENATED_OBJECTS_HOCON = """\
auth = { mcpAllowedHosts = [first] } { mcpAllowedHosts += second }
"""
APPEND_WITH_DELAYED_FALLBACK_HOCON = """\
base.mcpAllowedHosts = [first]
auth.mcpAllowedHosts = [previous]
auth = ${base} { mcpAllowedHosts += last }
"""
APPEND_AFTER_OBJECT_REPLACEMENT_HOCON = """\
auth = false
auth.mcpAllowedHosts += second
auth.mcpAllowedHosts += last
"""
DURATION_TEXT_HOCON = 'roots.docs { path = "/docs", displayName = 90 days }\n'
TRIPLE_TAB_HOCON = 'git.authorName = """before\tafter\nnext\tline"""\n'
NUMBERED_LIST_HOCON = """\
auth.mcpAllowedHosts = {
  10 = workstation
  note = example
  -1 = ignored
  0 = localhost
  "2147483648" = ignored
  "+2" = 0017
}
"""
NUMBERED_LIST_COLLISION_HOCON = 'auth.mcpAllowedHosts = { 0 = first, "00" = other }\n'
VALUE_INCLUDE_HOCON = (
    'roots.docs { path = "/docs", displayName = Guides include "API" }\n'
)
REFERENCE_AND_INCLUDE_HOCON = 'host = ${PLAINBASE_HOST}\ninclude "site.conf"\n'
INCLUDE_AS_KEY_HOCON = 'include = foo\nhost = include "literal"\n'
BOM_WHITESPACE_HOCON = (
    'host = \ufefflocalhost\ufeff\ngit.authorName = "inside\ufeffquotes"\n'
)
OVERRIDDEN_LITERAL_RANK_HOCON = """\
roots.archive.path = /archive
roots.zulu = { path = /old }
roots.zulu.editable = false
roots.zulu.path = /zulu
"""
REPLACED_BETWEEN_OVERRIDES_RANK_HOCON = """\
roots.archive.path = /archive
roots.zulu.path = /zulu
roots.zulu = { editable = false }
roots.zulu.editable = false
"""
MULTIPLE_UNSUPPORTED_VALUES_HOCON = """\
git.enabled = true-crime
port = "12_34"
auth.trustedProxy = [["nested"]]
"""


@pytest.mark.parametrize(
    ("source", "expected"),
    [
        (
            NUMERIC_TEXT_HOCON,
            {
                "contentDir": "0017",
                "auth": {"mcpAllowedHosts": ["0080", "3e2", "false"]},
                "git": {"authorName": "id--0003"},
            },
        ),
        (
            COMMENTS_HOCON,
            {
                "contentDir": "/srv/docs",
                "host": "localhost",
                "git": {"authorName": "https://example.test/#literal"},
            },
        ),
        (
            UNQUOTED_TEXT_HOCON,
            {
                "contentDir": "true-crime",
                "auth": {"proxySecret": "true-false-null-WiThCase"},
                "git": {"authorName": "false  null quoted   0017"},
            },
        ),
        (APPEND_ABSENT_HOCON, {"auth": {"mcpAllowedHosts": ["workstation"]}}),
        (
            APPEND_EXISTING_HOCON,
            {"auth": {"mcpAllowedHosts": ["first", "workstation", "0017"]}},
        ),
        (
            APPEND_CONCATENATED_OBJECTS_HOCON,
            {"auth": {"mcpAllowedHosts": ["first", "second"]}},
        ),
        (
            DURATION_TEXT_HOCON,
            {"roots": {"docs": {"path": "/docs", "displayName": "90 days"}}},
        ),
        (TRIPLE_TAB_HOCON, {"git": {"authorName": "before\tafter\nnext\tline"}}),
        (
            NUMBERED_LIST_HOCON,
            {"auth": {"mcpAllowedHosts": ["localhost", "0017", "workstation"]}},
        ),
        (
            VALUE_INCLUDE_HOCON,
            {"roots": {"docs": {"path": "/docs", "displayName": "Guides include API"}}},
        ),
        (
            BOM_WHITESPACE_HOCON,
            {"host": "localhost", "git": {"authorName": "inside\ufeffquotes"}},
        ),
    ],
    ids=[
        "numeric-text",
        "comments",
        "unquoted-text",
        "append-absent",
        "append-existing",
        "append-concatenated-objects",
        "duration-text",
        "triple-tab",
        "numbered-list",
        "include-as-value",
        "bom-whitespace",
    ],
)
def test_typesafe_values(tmp_path: Path, source: str, expected: dict[str, Any]) -> None:
    write(tmp_path, "plainbase.conf", source)

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    assert read_toml(tmp_path, "plainbase.toml") == expected


@pytest.mark.parametrize(
    ("source", "rank"),
    [
        (OVERRIDDEN_ROOT_RANK_HOCON, ["zulu", "archive"]),
        (OVERRIDDEN_LITERAL_RANK_HOCON, ["archive", "zulu"]),
        (REPLACED_BETWEEN_OVERRIDES_RANK_HOCON, ["archive", "zulu"]),
    ],
    ids=["merged-object", "overridden-literal", "overridden-layer"],
)
def test_root_rank_after_separate_field_overrides(
    tmp_path: Path, source: str, rank: list[str]
) -> None:
    write(tmp_path, "roots.conf", source)

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    roots = read_toml(tmp_path, "roots.toml")["roots"]
    assert list(roots) == rank
    assert roots["zulu"] == {"path": "/zulu", "editable": False}


@pytest.mark.parametrize(
    ("source", "diagnostics"),
    [
        (APPEND_NESTED_LIST_HOCON, [(1, "expected a string")]),
        (APPEND_SCALAR_HOCON, [(2, "incompatible HOCON value types")]),
        (
            APPEND_WITH_DELAYED_FALLBACK_HOCON,
            [(3, "object and list substitutions are not converted")],
        ),
        (
            APPEND_AFTER_OBJECT_REPLACEMENT_HOCON,
            [(2, "previous += value"), (3, "previous += value")],
        ),
        (NUMBERED_LIST_COLLISION_HOCON, [(1, "duplicate numbered list index")]),
        (REFERENCE_AND_INCLUDE_HOCON, [(1, "PLAINBASE_HOST"), (2, "include")]),
        (INCLUDE_AS_KEY_HOCON, [(1, "include")]),
        (
            MULTIPLE_UNSUPPORTED_VALUES_HOCON,
            [
                (1, "expected true or false"),
                (2, "expected a signed"),
                (3, "expected a string"),
            ],
        ),
    ],
    ids=[
        "appended-list",
        "append-to-scalar",
        "append-with-delayed-fallback",
        "append-after-object-replacement",
        "numbered-index-collision",
        "reference-and-include",
        "include-as-key",
        "unsupported-values",
    ],
)
def test_refuses_ambiguous_shapes_with_all_locations(
    tmp_path: Path, source: str, diagnostics: list[tuple[int, str]]
) -> None:
    write(tmp_path, "plainbase.conf", source)
    write(tmp_path, "roots.conf", 'roots.docs { path = ["/docs"] }\n')

    result = run_converter(tmp_path)

    assert result.returncode == 1
    assert "Traceback" not in result.stderr
    messages = result.stderr.splitlines()
    for line, diagnostic in diagnostics:
        assert any(
            f"plainbase.conf:{line}:" in message and diagnostic in message
            for message in messages
        )
    assert any(
        "roots.conf:1:" in message and "expected a string" in message
        for message in messages
    )
    assert not list(tmp_path.glob("*.toml"))


def load_converter() -> dict[str, Any]:
    convert = runpy.run_path(str(SCRIPT))
    return convert["publish"].__globals__


def test_interrupted_publish_recovers_without_replacing_existing_file(
    tmp_path: Path,
) -> None:
    write(tmp_path, "plainbase.conf", MINIMAL_HOCON)
    write(tmp_path, "roots.conf", MULTI_ROOT_HOCON)
    interruption = subprocess.run(
        [
            sys.executable,
            "-c",
            """
import os, runpy, sys
sys.argv = sys.argv[1:]
config = runpy.run_path(sys.argv[0])
main = config["main"]
scope = main.__globals__
real_rename = scope["rename_new"]

def interrupted_rename(source, target):
    real_rename(source, target)
    os._exit(71)

scope["rename_new"] = interrupted_rename
main()
""",
            str(SCRIPT),
            str(tmp_path),
        ],
        check=False,
    )
    assert interruption.returncode == 71
    target = tmp_path / "plainbase.toml"
    assert target.exists()
    original = target.stat()
    assert not (tmp_path / "roots.toml").exists()

    result = run_converter(tmp_path)

    assert result.returncode == 0, result.stderr
    assert os.path.samestat(original, target.stat())
    assert read_toml(tmp_path, "plainbase.toml") == MINIMAL_TOML
    assert read_toml(tmp_path, "roots.toml") == MULTI_ROOT_TOML


@pytest.mark.parametrize("replace_first", [False, True])
def test_publish_conflict_leaves_published_names_in_place(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, replace_first: bool
) -> None:
    converter = load_converter()
    original_rename = converter["rename_new"]
    first, second = tmp_path / "plainbase.toml", tmp_path / "roots.toml"

    def conflicting_rename(source: Path, target: Path) -> None:
        if target == second:
            second.write_text("# another writer\n", encoding="utf-8")
        original_rename(source, target)

    def check_identity(original: Any, current: Any) -> bool:
        if replace_first and same_stat(original, current):
            replacement = tmp_path / "replacement"
            replacement.write_text("# editor replacement\n", encoding="utf-8")
            replacement.replace(first)
            return True
        return same_stat(original, current)

    same_stat = converter["os"].path.samestat
    monkeypatch.setattr(converter["os"].path, "samestat", check_identity)
    monkeypatch.setitem(converter, "rename_new", conflicting_rename)

    with pytest.raises(FileExistsError):
        converter["publish"](
            tmp_path, {first: "# first output\n", second: "# second output\n"}
        )

    assert first.read_text() == "# first output\n"
    assert second.read_text() == "# another writer\n"
    assert set(tmp_path.iterdir()) == {first, second}


def test_recovery_refuses_a_different_published_file(tmp_path: Path) -> None:
    write(tmp_path, "plainbase.conf", MINIMAL_HOCON)
    write(tmp_path, "roots.conf", MULTI_ROOT_HOCON)
    write(
        tmp_path,
        "plainbase.toml",
        '# editor comment\ncontentDir = "/plainbase-converter-fixture/content"\n',
    )
    before = directory_hashes(tmp_path)

    result = run_converter(tmp_path)

    assert result.returncode == 1
    assert "plainbase.toml" in result.stderr
    assert "differs" in result.stderr
    assert "move it aside" in result.stderr
    assert directory_hashes(tmp_path) == before


@pytest.mark.parametrize("replacement", [b"# editor replacement\n", None])
def test_recovery_reports_a_published_file_changed_during_rename(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    replacement: bytes | None,
) -> None:
    write(tmp_path, "plainbase.conf", MINIMAL_HOCON)
    initial = run_converter(tmp_path)
    assert initial.returncode == 0, initial.stderr
    write(tmp_path, "roots.conf", MULTI_ROOT_HOCON)
    first, second = tmp_path / "plainbase.toml", tmp_path / "roots.toml"
    converter = load_converter()
    original_rename = converter["rename_new"]

    def change_first(source: Path, target: Path) -> None:
        assert target == second
        if replacement is None:
            first.unlink()
        else:
            incoming = tmp_path / "replacement"
            incoming.write_bytes(replacement)
            incoming.replace(first)
        original_rename(source, target)

    monkeypatch.setitem(converter, "rename_new", change_first)
    monkeypatch.setattr(sys, "argv", [str(SCRIPT), str(tmp_path)])

    assert converter["main"]() == 1
    assert "recovery publication conflict" in capsys.readouterr().err
    assert read_toml(tmp_path, "roots.toml") == MULTI_ROOT_TOML
    if replacement is None:
        assert not first.exists()
    else:
        assert first.read_bytes() == replacement
    assert not list(tmp_path.glob(".plainbase-converter-*"))
