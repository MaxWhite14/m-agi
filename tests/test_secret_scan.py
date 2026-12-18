"""Tests for secret_scan.py: pattern detection, diff scope, exit codes.

Fake secrets are built by concatenation so this file never contains a literal
secret-shaped string (which would trip the kit's own scanners)."""
import contextlib
import io
import os
import subprocess
import tempfile
import unittest
from unittest import mock

from helpers import CLAUDE_SCRIPTS, load_module

ss = load_module(CLAUDE_SCRIPTS / "secret_scan.py", "secret_scan")

AWS_KEY = "AKIA" + "B" * 16
SLACK_TOKEN = "xoxb-" + "1234567890-abc"
GITHUB_TOKEN = "ghp_" + "a" * 36
STRIPE_KEY = "sk_live_" + "a1B2" * 6
ANTHROPIC_KEY = "sk-ant-" + "x" * 24
GENERIC = 'api_key = "' + "supersecretvalue123" + '"'
PRIVATE_KEY = "-----BEGIN RSA PRIVATE" + " KEY-----"
ALNUM = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8s9T0u1V2w3X4y5Z6"
OPENAI_PROJ = "sk-" + "proj-" + ALNUM[:40]
OPENAI_LEGACY = "sk-" + ALNUM[:48]
GITLAB = "glpat" + "-" + ALNUM[:20]
NPM = "npm" + "_" + ALNUM[:36]
GITHUB_FINE = "github" + "_pat_" + ALNUM[:40]
ENCRYPTED_KEY = "-----BEGIN ENCRYPTED PRIVATE" + " KEY-----"
PUTTY = "PuTTY-User-" + "Key-File-3: ssh-ed25519"
AZURE = "DefaultEndpointsProtocol=https;Account" + "Key=" + ALNUM[:44] + "=="
SLACK_HOOK = "https://hooks.slack" + ".com/services/T0000/B0000/" + ALNUM[:24]
STRIPE_RESTRICTED = "rk" + "_live_" + ALNUM[:24]
URL_CREDS = "postgres://admin:" + "Sup3rS3cret" + "@db.internal:5432/app"
ENV_ASSIGN = "DB_PASS" + "WORD=" + "Sup3rS3cret" + "Value"
YAML_ASSIGN = "api" + "_key: " + "abcd1234" + "efgh5678"


def as_added_diff(*lines):
    return "\n".join("+" + l for l in lines) + "\n"


class TestRegexScan(unittest.TestCase):
    def test_detects_known_secret_shapes(self):
        cases = {
            "AWS access key id": AWS_KEY,
            "Slack token": SLACK_TOKEN,
            "GitHub token": GITHUB_TOKEN,
            "Stripe live key": STRIPE_KEY,
            "Anthropic API key": ANTHROPIC_KEY,
            "Generic API key/token": GENERIC,
            "Private key block": PRIVATE_KEY,
        }
        for name, payload in cases.items():
            with self.subTest(pattern=name):
                findings = ss.regex_scan(as_added_diff(f"x = {payload}"))
                self.assertTrue(
                    any(f[0] == name for f in findings),
                    f"{name} not detected in: {payload!r}",
                )

    def names(self, line):
        return {f[0] for f in ss.regex_scan(as_added_diff(line))}

    def test_detects_previously_missed_shapes(self):
        cases = {
            "OpenAI API key": [OPENAI_PROJ, OPENAI_LEGACY],
            "GitLab token": [GITLAB],
            "npm token": [NPM],
            "GitHub fine-grained token": [GITHUB_FINE],
            "Private key block": [ENCRYPTED_KEY],
            "PuTTY private key": [PUTTY],
            "Azure storage key": [AZURE],
            "Slack webhook": [SLACK_HOOK],
            "Stripe live key": [STRIPE_RESTRICTED],
            "Credentials in URL": [URL_CREDS],
            "Generic API key/token": [ENV_ASSIGN, YAML_ASSIGN],
        }
        for name, payloads in cases.items():
            for payload in payloads:
                with self.subTest(pattern=name, payload=payload):
                    self.assertIn(name, self.names(payload))

    def test_placeholders_are_not_generic_secrets(self):
        for line in (
            "token = \"${{ secrets.GITHUB_" + "TOKEN }}\"",
            "api_key: ${{ secrets.API_" + "KEY }}",
            "PASS" + "WORD=${DB_PASSWORD_2024}",
            "PASS" + "WORD=$DB_PASSWORD_2024",
            "api_key = \"<your-api-key-123>\"",
            "secret = \"changeme12345\"",
            "token = \"xxxx1234xxxx5678\"",
            "api_key = \"your-api-key-1234\"",
            "postgres://user:" + "${DB_PASS}" + "@localhost/app",
            "postgres://user:" + "<password>" + "@localhost/app",
            "token = make_token_v2(user)",
        ):
            with self.subTest(line=line):
                self.assertEqual(self.names(line), set())

    def test_generic_length_boundary(self):
        self.assertEqual(self.names("api" + "_key=" + "abcd1234efg"), set())
        self.assertIn("Generic API key/token",
                      self.names("api" + "_key=" + "abcd1234efgh"))

    def test_clean_diff_has_no_findings(self):
        diff = as_added_diff("def add(a, b):", "    return a + b")
        self.assertEqual(ss.regex_scan(diff), [])

    def test_only_added_lines_are_scanned(self):
        # the secret is on a removed line — must not be flagged
        diff = "-x = " + AWS_KEY + "\n context line\n"
        self.assertEqual(ss.regex_scan(diff), [])

    def test_file_header_is_not_scanned(self):
        diff = "+++ b/" + AWS_KEY + "\n"
        self.assertEqual(ss.regex_scan(diff), [])


class TestMainInGitRepo(unittest.TestCase):
    """Integration: real git repo, staged scope, exit codes. gitleaks is
    disabled via mock so results are deterministic on any machine."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.prev_cwd = os.getcwd()
        os.chdir(self.tmp.name)
        for cmd in (
            ["git", "init", "-q"],
            ["git", "config", "user.email", "t@t.t"],
            ["git", "config", "user.name", "t"],
        ):
            subprocess.run(cmd, check=True, capture_output=True)
        with open("base.txt", "w") as f:
            f.write("hello\n")
        subprocess.run(["git", "add", "."], check=True, capture_output=True)
        subprocess.run(["git", "commit", "-q", "-m", "init"], check=True,
                       capture_output=True)

    def tearDown(self):
        os.chdir(self.prev_cwd)
        self.tmp.cleanup()

    def run_main(self, *args):
        with mock.patch("shutil.which", return_value=None), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            code = ss.main(list(args))
        return code, out.getvalue()

    def test_staged_secret_blocks(self):
        with open("config.py", "w") as f:
            f.write("aws = '" + AWS_KEY + "'\n")
        subprocess.run(["git", "add", "config.py"], check=True, capture_output=True)
        code, out = self.run_main("--staged")
        self.assertEqual(code, 1)
        self.assertIn("POTENTIAL SECRETS FOUND", out)

    def test_clean_staged_passes(self):
        with open("clean.py", "w") as f:
            f.write("x = 1\n")
        subprocess.run(["git", "add", "clean.py"], check=True, capture_output=True)
        code, out = self.run_main("--staged")
        self.assertEqual(code, 0)
        self.assertIn("clean", out)

    def test_unstaged_secret_found_without_staged_flag(self):
        # unstaged change must be visible in default mode but NOT in --staged
        with open("base.txt", "a") as f:
            f.write("token = '" + GITHUB_TOKEN + "'\n")
        code_default, _ = self.run_main()
        code_staged, _ = self.run_main("--staged")
        self.assertEqual(code_default, 1)
        self.assertEqual(code_staged, 0)

    def test_untracked_secret_found_without_staged_flag(self):
        """Secret in a new untracked file is flagged in default mode and ignored in --staged."""
        with open("new_secret.py", "w", encoding="utf-8") as f:
            f.write("token = '" + GITHUB_TOKEN + "'\n")
        code_default, out_default = self.run_main()
        code_staged, _ = self.run_main("--staged")
        self.assertEqual(code_default, 1)
        self.assertIn("POTENTIAL SECRETS FOUND", out_default)
        self.assertEqual(code_staged, 0)

    def test_untracked_binary_and_oversized_files_are_skipped(self):
        """Binary and oversized untracked files are safely skipped without crashing or false positives."""
        with open("blob.bin", "wb") as f:
            f.write(b"\x00\x01" + AWS_KEY.encode())
        with open("huge.txt", "wb") as f:
            f.write(b"a" * (ss.MAX_UNTRACKED_BYTES + 10) + AWS_KEY.encode())
        code, out = self.run_main()
        self.assertEqual(code, 0)
        self.assertIn("RESULT: clean", out)


class TestGitFailures(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.prev_cwd = os.getcwd()
        os.chdir(self.tmp.name)

    def tearDown(self):
        os.chdir(self.prev_cwd)
        self.tmp.cleanup()

    def run_main(self, *args):
        env = {"GIT_CEILING_DIRECTORIES": os.path.dirname(self.tmp.name)}
        with mock.patch.dict(os.environ, env), \
                mock.patch("shutil.which", return_value=None), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            return ss.main(list(args)), out.getvalue()

    def test_outside_repo_cannot_run(self):
        for args in ((), ("--staged",)):
            with self.subTest(args=args):
                code, out = self.run_main(*args)
                self.assertEqual(code, 2)
                self.assertNotIn("RESULT: clean", out)

    def test_non_utf8_staged_file_is_scanned(self):
        for cmd in (["git", "init", "-q"], ["git", "config", "user.email", "t@t.t"],
                    ["git", "config", "user.name", "t"]):
            subprocess.run(cmd, check=True, capture_output=True)
        with open("latin1.txt", "wb") as f:
            f.write(b"caf\xe9 \xff\nkey = '" + AWS_KEY.encode() + b"'\n")
        subprocess.run(["git", "add", "latin1.txt"], check=True, capture_output=True)
        code, out = self.run_main("--staged")
        self.assertEqual(code, 1)
        self.assertIn("AWS access key id", out)


class TestGitleaksIntegrationContract(unittest.TestCase):
    def test_gitleaks_receives_same_diff(self):
        """gitleaks_scan must be fed the exact diff text (scope consistency)."""
        captured = {}

        def fake_run(cmd, **kwargs):
            captured["cmd"] = cmd
            captured["input"] = kwargs.get("input")
            return subprocess.CompletedProcess(cmd, 0, stdout="ok", stderr="")

        diff = as_added_diff("x = 1")
        with mock.patch("shutil.which", return_value="/usr/bin/gitleaks"), \
                mock.patch.object(ss, "run", side_effect=fake_run), \
                contextlib.redirect_stdout(io.StringIO()):
            result = ss.gitleaks_scan(diff)
        self.assertIs(result, False)
        self.assertEqual(captured["input"], diff)
        self.assertIn("stdin", captured["cmd"])


if __name__ == "__main__":
    unittest.main()
