"""ZCode PermissionRequest hook: local rules for Bash commands.

Verdicts: allow (read-only tools, git reads, listed project tools), deny (clearly
dangerous words, with a message), or nothing printed, which leaves the decision
to the human. Lists and text patterns come from policy.json next to this file.
"""
import json
import re
import shlex
import sys
from pathlib import Path

ASK, ALLOW, DENY = "ask", "allow", "deny"
ROOT_TARGETS = {"/", "/*", "~", "~/", "~/*", "/Users", "/Users/", "/Users/*", "/home", "/home/"}
SYSTEM_PREFIXES = ("/etc", "/System", "/Library", "/usr", "/bin", "/sbin", "/private", "/var/root", "/boot")
SAFE_DEVICES = ("/dev/null", "/dev/stdout", "/dev/stderr", "/dev/tty")
SEPARATORS = (";", "&&", "||", "|", "&")
PUNCTUATION = "&|;<>"
SUPPORTED_PUNCT = SEPARATORS + (">", ">>", ">&")
INTERPRETER = re.compile(r"^(?:[a-z]*sh|python[0-9.]*|perl|ruby|node|php|deno|bun)$")
WORD = re.compile(r"^[A-Za-z0-9_.-]+$")
ASSIGNMENT = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")

MESSAGES = {
    "privilege": "Privilege escalation is blocked: run the command without sudo, or ask the user to run it.",
    "power": "Shutting down or restarting the machine is blocked.",
    "disk": "Formatting or partitioning a disk is blocked.",
    "device": "Writing to a raw device is blocked.",
    "security": "Disabling a system security mechanism is blocked.",
    "root_permissions": "Changing permissions or owner of the file system root is blocked.",
    "root_target": "Deleting the file system root, a home directory or a users directory is blocked.",
    "history": "Rewriting git history is blocked.",
    "force_push": "Force-pushing rewrites remote history and is blocked.",
    "reset_hard": "git reset --hard discards uncommitted changes and is blocked.",
    "clean_x": "git clean with -x also deletes ignored files and is blocked.",
    "system_write": "Writing into a system directory or a device is blocked.",
    "download": "Piping a download into a shell or an interpreter is blocked: save the file, read it, and run it only after the user's approval.",
}


def is_system(token):
    if token.startswith(SYSTEM_PREFIXES):
        return True
    return token.startswith("/dev/") and token not in SAFE_DEVICES


def outside_quotes(text, chars):
    """True when one of chars appears in text outside single and double quotes."""
    quote = None
    i = 0
    while i < len(text):
        c = text[i]
        if quote == "'":
            if c == "'":
                quote = None
        elif quote == '"':
            if c == "\\":
                i += 1
            elif c == '"':
                quote = None
        elif c == "\\":
            i += 1
        elif c in "'\"":
            quote = c
        elif c in chars:
            return True
        i += 1
    return False


def has_expansion(text):
    """True when a $ or a backtick can expand: outside single quotes the words are not known."""
    quote = None
    i = 0
    while i < len(text):
        c = text[i]
        if quote == "'":
            if c == "'":
                quote = None
        elif c == "\\":
            i += 1
        elif c in "'\"":
            quote = c
        elif c in "$`":
            return True
        i += 1
    return False


def blank_single_quotes(text):
    """The text with single-quoted parts emptied: inside single quotes nothing is ever executed."""
    out = []
    quoted = False
    for c in text:
        if c == "'":
            quoted = not quoted
            out.append(c)
        else:
            out.append("" if quoted else c)
    return "".join(out)


def split_segments(text):
    """Segments of words between ; && || | and &; None when the text cannot be structured."""
    if "<<" in text or "\\\n" in text or has_expansion(text):
        return None
    if outside_quotes(text, "\n()\r\f\v\0"):
        return None
    lexer = shlex.shlex(text, posix=True, punctuation_chars="|&;<>")
    lexer.whitespace_split = True
    lexer.commenters = ""  # a plain character: never let it hide the rest of a line
    try:
        tokens = list(lexer)
    except ValueError:
        return None
    if any(token and all(c in PUNCTUATION for c in token) and token not in SUPPORTED_PUNCT
           for token in tokens):
        # operators like |& or &> are not understood here: leave the decision to the human
        return None
    segments = [[]]
    for token in tokens:
        if token in SEPARATORS:
            segments.append([])
        else:
            segments[-1].append(token)
    return segments


def command_of(tokens):
    """The command word and its arguments after leading NAME=value assignments."""
    i = 0
    while i < len(tokens) and ASSIGNMENT.match(tokens[i]):
        i += 1
    if i == len(tokens):
        return None, []
    return tokens[i], tokens[i + 1:]


def block_reason(segments):
    """A message when the words of the command match a blocking rule, else None."""
    heads = []
    for tokens in segments:
        head, args = command_of(tokens)
        heads.append(head)
        if head is None:
            continue
        if head in ("sudo", "doas", "su"):
            return MESSAGES["privilege"]
        if head in ("shutdown", "reboot", "halt", "poweroff"):
            return MESSAGES["power"]
        if head.startswith(("mkfs", "newfs")) or head in ("fdisk", "wipefs"):
            return MESSAGES["disk"]
        if head == "diskutil" and args and args[0].startswith(("erase", "partition", "zero")):
            return MESSAGES["disk"]
        if head == "dd" and any(a.startswith("of=/dev/") and a != "of=/dev/null" for a in args):
            return MESSAGES["device"]
        if (head == "csrutil" and "disable" in args) or (head == "spctl" and any(a.endswith("disable") for a in args)):
            return MESSAGES["security"]
        if head in ("chmod", "chown", "chgrp") and args and args[-1] == "/":
            return MESSAGES["root_permissions"]
        if head == "rm" and next((a for a in args if not a.startswith("-")), None) in ROOT_TARGETS:
            return MESSAGES["root_target"]
        if head == "git":
            if "filter-branch" in args or "filter-repo" in args:
                return MESSAGES["history"]
            if "push" in args and any(a in ("--force", "-f", "--force-with-lease") for a in args[args.index("push"):]):
                return MESSAGES["force_push"]
            if "reset" in args and "--hard" in args[args.index("reset"):]:
                return MESSAGES["reset_hard"]
            if "clean" in args and any(re.match(r"^-[A-Za-z]*[xX]", a) for a in args[args.index("clean"):]):
                return MESSAGES["clean_x"]
        for i, token in enumerate(tokens):
            if token in (">", ">>") and i + 1 < len(tokens) and is_system(tokens[i + 1]):
                return MESSAGES["system_write"]
        if head == "tee" and any(is_system(a) for a in args if not a.startswith("-")):
            return MESSAGES["system_write"]
    for i, head in enumerate(heads):
        # a download followed anywhere by a shell or an interpreter, as in `curl URL | sh`
        if head in ("curl", "wget") and any(INTERPRETER.match(h) for h in heads[i + 1:] if h):
            return MESSAGES["download"]
    return None


def strip_redirects(tokens):
    """The words of a segment without the allowed redirection forms; None when another form is present."""
    rest = []
    i = 0
    while i < len(tokens):
        token = tokens[i]
        if "<" in token or ">" in token:
            # shlex keeps 2>&1 and >&2 as one operator token, after a possible fd word
            fd = rest.pop() if rest and rest[-1] in ("1", "2") else None
            following = tokens[i + 1:i + 2]
            if token in (">", ">>") and following == ["/dev/null"]:
                i += 2
            elif token == ">&" and following in (["1"], ["2"]):
                i += 2
            else:
                return None
        else:
            rest.append(token)
            i += 1
    return rest


def assignment_blocked(name, rules):
    """zsh ties lowercase arrays to PATH-like variables, so names are compared in upper case."""
    name = name.upper()
    return (name in rules.get("names", []) or name.startswith(tuple(rules.get("prefixes", [])))
            or name.endswith(tuple(rules.get("suffixes", []))))


def git_allowed(args, git):
    i = 0
    while i < len(args) and args[i] in git.get("global_options", []):
        i += 2 if args[i] == "-C" else 1
    if i >= len(args):
        return False
    sub, rest = args[i], args[i + 1:]
    if any(a.startswith(p) for a in rest for p in git.get("free_forbidden_prefixes", [])):
        return False
    if sub in git.get("free", []):
        return not (sub in git.get("url_subcommands", []) and any("::" in a for a in rest))
    if sub == "config":
        nonflags = []
        i = 0
        while i < len(rest):
            a = rest[i]
            if a in git.get("flag_only", {}).get("config", []):
                i += 2 if a in git.get("config_takes_value", []) else 1
            elif a.startswith("-"):
                return False
            else:
                nonflags.append(a)
                i += 1
        return len(nonflags) <= 2 and any(a in git.get("config_required", []) for a in rest)
    if sub in git.get("flag_only", {}):
        value_next = False
        for a in rest:
            if value_next:
                value_next = False
            elif a in git["flag_only"][sub]:
                value_next = a in git.get("flag_only_takes_value", [])
            elif any(a.startswith(p) for p in git.get("flag_only_prefixes", []) if sub in ("branch", "tag")):
                pass
            else:
                return False
        return True
    if sub in git.get("subcommand_only", {}):
        if rest and rest[0] in git["subcommand_only"][sub]:
            return True
        return sub == "remote" and all(a in git.get("remote_flags", []) for a in rest)
    return False


def project_tool_allowed(head, args, tools):
    if any(a.startswith(p) for a in args for p in tools.get("forbidden", {}).get(head, [])):
        return False
    if head in tools.get("subcommand_only", {}):
        named = [a for a in args if not a.startswith("-")]
        if named and named[0] not in tools["subcommand_only"][head] \
                and not (named[0].startswith((".", "/")) or "/" in named[0]):
            # a path operand runs the tool's default (read-only) action, like `ruff .`
            return False
    return True


def python_allowed(args, conf, tools):
    i = 0
    while i < len(args) and args[i] in conf.get("flags", []):
        i += 1
    if i == len(args):
        return any(a in ("-V", "--version", "-h", "--help") for a in args)
    if args[i] in conf.get("scripts", []):
        return True  # a kit script by its exact installed path
    if args[i] == "-m" and i + 1 < len(args) and args[i + 1] in conf.get("modules", []):
        module = args[i + 1]
        return not any(a.startswith(p) for a in args[i + 2:] for p in tools.get("forbidden", {}).get(module, []))
    return False


def npm_allowed(args, conf):
    if not args or any(a.startswith(p) for a in args for p in conf.get("forbidden", [])):
        return False
    if args[0] in conf.get("reads", []) or args[0] in ("test", "t"):
        return True
    return args[0] in ("run", "run-script") and len(args) > 1 and args[1] in conf.get("scripts", [])


def make_allowed(args, conf):
    target_seen = False
    value_next = False
    for a in args:
        if value_next:
            value_next = False
        elif a in conf.get("flags", []):
            value_next = a in conf.get("flags_taking_value", [])
        elif a.startswith("-j"):
            pass
        elif a.startswith("-") or a not in conf.get("targets", []):
            return False
        else:
            target_seen = True
    return target_seen


def segment_allowed(tokens, policy):
    rest = strip_redirects(tokens)
    if rest is None:
        return False
    blocked = policy.get("assignment_blocked", {})
    while rest and ASSIGNMENT.match(rest[0]):
        if assignment_blocked(rest[0].split("=", 1)[0], blocked):
            return False
        rest.pop(0)
    if not rest:
        return False
    head, args = rest[0], rest[1:]
    if not WORD.match(head):
        return False
    if head == "cd":
        return len(args) <= 1 and not any(a.startswith("-") for a in args)
    if head == "find":
        return not any(a.startswith(p) for a in args for p in policy.get("find_forbidden_prefixes", []))
    if head in policy.get("read_only_tools", []):
        return not any(a.startswith(p) for a in args for p in policy.get("tool_forbidden_prefixes", {}).get(head, []))
    tools = policy.get("project_tools", {})
    if head == "git":
        return git_allowed(args, policy.get("git", {}))
    if head in tools.get("heads", []):
        return project_tool_allowed(head, args, tools)
    if head == "coverage":
        return bool(args) and args[0] in tools.get("coverage", {}).get("actions", [])
    if head in tools.get("python", {}).get("heads", []):
        return python_allowed(args, tools["python"], tools)
    if head in tools.get("pip", {}).get("heads", []):
        return bool(args) and args[0] in tools["pip"].get("actions", [])
    if head == "npm":
        return npm_allowed(args, tools.get("npm", {}))
    if head == "make":
        return make_allowed(args, tools.get("make", {}))
    if head in ("go", "cargo"):
        return bool(args) and args[0] in tools.get(head, [])
    return False


def decide_with_reason(command, policy):
    """(verdict, message): allow / deny with a message / ask."""
    policy = policy if isinstance(policy, dict) else {}
    if not isinstance(command, str) or not command.strip():
        return ASK, None
    text = command.strip()
    rules = policy.get("deny", [])
    for rule in rules:
        if rule.get("always") and re.search(rule["pattern"], text, re.IGNORECASE):
            return DENY, rule.get("message")
    segments = split_segments(text)
    if segments is None:
        # not a plain sequence of words: fall back to the text patterns, without single-quoted parts
        visible = blank_single_quotes(text)
        for rule in rules:
            if not rule.get("always") and re.search(rule["pattern"], visible, re.IGNORECASE):
                return DENY, rule.get("message")
        return ASK, None
    reason = block_reason(segments)
    if reason:
        return DENY, reason
    if any(re.search(rule["pattern"], text, re.IGNORECASE) for rule in policy.get("sensitive", [])):
        return ASK, None
    if all(segment_allowed(tokens, policy) for tokens in segments):
        return ALLOW, None
    return ASK, None


def decide(command, policy):
    return decide_with_reason(command, policy)[0]


def load_policy():
    try:
        data = json.loads(Path(__file__).resolve().with_name("policy.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return {}
    return data if isinstance(data, dict) else {}


def answer(event, behavior, message=None):
    """Print the verdict in the shape of the event; ZCode validates the shape strictly."""
    output = {"hookEventName": event}
    if event == "PreToolUse":
        # decided before any permission request: allow skips the prompt, deny blocks the tool
        output["permissionDecision"] = behavior
        if message:
            output["permissionDecisionReason"] = message
    else:
        decision = {"behavior": behavior}
        if message:
            decision["message"] = message
        output["decision"] = decision
    print(json.dumps({"hookSpecificOutput": output}))


def main():
    try:
        data = json.loads(sys.stdin.read())
        if not isinstance(data, dict):
            return 0
        event = data.get("hook_event_name")
        if event not in ("PermissionRequest", "PreToolUse") or data.get("tool_name") != "Bash":
            return 0
        tool_input = data.get("tool_input")
        if not isinstance(tool_input, dict):
            return 0
        verdict, reason = decide_with_reason(tool_input.get("command") or tool_input.get("cmd"), load_policy())
        if verdict == ALLOW:
            answer(event, "allow")
        elif verdict == DENY:
            answer(event, "deny", reason)
    except Exception:  # any failure leaves the decision to the human
        return 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
