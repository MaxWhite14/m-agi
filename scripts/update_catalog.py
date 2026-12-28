#!/usr/bin/env python3
"""Fetch, aggregate, normalize, and validate catalog/registry.json.

Pure Python 3 stdlib script (Python >= 3.9) that fetches ACP agents, MCP
servers, and agent skills from open registries and GitHub APIs, merges with
an existing baseline on transient failures, and writes schema_version=1 JSON.
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import pathlib
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Dict, List, Optional, Tuple

SCHEMA_VERSION = 1
MAX_ITEMS_PER_CATEGORY = 80
MAX_SUMMARY_LEN = 110
USER_AGENT = "m-agi-catalog-updater"

ACP_REGISTRY_URL = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json"
MCP_REGISTRY_URL = "https://registry.modelcontextprotocol.io/v0.1/servers"
GITHUB_MCP_SEARCH_URL = (
    "https://api.github.com/search/repositories"
    "?q=topic:mcp-server+stars:>100&sort=stars&order=desc&per_page=50"
)
GITHUB_SKILLS_SEARCH_URL = (
    "https://api.github.com/search/repositories"
    "?q=topic:agent-skills+OR+topic:claude-skills+stars:>50&sort=stars&order=desc&per_page=40"
)

CURATED_SKILL_REPOS: Tuple[str, ...] = (
    "anthropics/skills",
    "vercel-labs/agent-skills",
    "obra/superpowers",
    "trailofbits/skills",
    "ComposioHQ/awesome-claude-skills",
)

GROUP_KEYWORDS: Tuple[Tuple[str, Tuple[str, ...]], ...] = (
    ("OFFICE", ("pdf", "docx", "xlsx", "pptx", "doc", "spreadsheet", "slide", "office")),
    ("PLAN", ("plan", "brainstorm", "spec", "design-doc", "architect", "roadmap", "task")),
    ("QUALITY", ("test", "tdd", "debug", "review", "lint", "audit", "security", "verify", "eval")),
    ("DEVOPS", ("deploy", "docker", "ci", "cd", "k8s", "terraform", "infra", "cloud", "git")),
    ("DATA", ("sql", "db", "data", "csv", "etl", "analytics", "postgres", "query")),
    ("TEXT", ("write", "prose", "docs", "readme", "copy", "translate", "markdown")),
    ("CODE", ("code", "react", "next", "typescript", "python", "rust", "frontend", "web", "api")),
)

GITHUB_URL_RE = re.compile(
    r"^https?://(?:www\.)?github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+?)(?:\.git|/.*)?$"
)
SLUG_RE = re.compile(r"[^a-z0-9]+")


def utc_now_iso() -> str:
    """Return current UTC timestamp in ISO-8601 Z format."""
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def slugify(value: str) -> str:
    """Convert arbitrary text into a lowercase hyphenated identifier."""
    cleaned = SLUG_RE.sub("-", value.strip().lower()).strip("-")
    return cleaned or "item"


def clean_summary(text: Optional[str], fallback: str = "Community agent capability.") -> str:
    """Collapse text to a single clean line of at most MAX_SUMMARY_LEN chars."""
    raw = (text or "").replace("\r", " ").replace("\n", " ").replace("\t", " ")
    collapsed = re.sub(r"\s+", " ", raw).strip()
    if not collapsed:
        collapsed = fallback
    if len(collapsed) <= MAX_SUMMARY_LEN:
        return collapsed
    cut = collapsed[: MAX_SUMMARY_LEN - 3].rsplit(" ", 1)[0].strip(" ,;:-")
    if len(cut) < 20:
        cut = collapsed[: MAX_SUMMARY_LEN - 3].strip()
    return f"{cut}..."


def parse_github_owner_repo(url: Optional[str]) -> Optional[Tuple[str, str]]:
    """Extract (owner, repo) from a GitHub repository URL."""
    if not url or not isinstance(url, str):
        return None
    match = GITHUB_URL_RE.match(url.strip())
    if not match:
        return None
    owner, repo = match.group(1), match.group(2)
    return owner, repo


def build_headers(url: str) -> Dict[str, str]:
    """Construct safe HTTP request headers, scoping GITHUB_TOKEN to GitHub hosts."""
    parsed = urllib.parse.urlparse(url)
    host = (parsed.hostname or "").lower()
    headers: Dict[str, str] = {
        "User-Agent": USER_AGENT,
        "Accept": "application/vnd.github+json" if host == "api.github.com" else "application/json",
    }
    token = os.environ.get("GITHUB_TOKEN", "").strip()
    if token and host == "api.github.com":
        headers["Authorization"] = f"Bearer {token}"
    return headers


def fetch_json(url: str, timeout: int = 20) -> Optional[Any]:
    """Fetch and decode JSON from an HTTPS URL, returning None on any error."""
    req = urllib.request.Request(url, headers=build_headers(url), method="GET")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
        return json.loads(raw)
    except (urllib.error.URLError, urllib.error.HTTPError, TimeoutError, OSError, ValueError) as exc:
        print(f"[warn] failed to fetch {url}: {exc}", file=sys.stderr)
        return None


def fetch_text_prefix(url: str, max_bytes: int = 2048, timeout: int = 10) -> Optional[str]:
    """Fetch up to max_bytes of UTF-8 text from an HTTPS URL, returning None on error."""
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT}, method="GET")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            chunk = resp.read(max_bytes)
        return chunk.decode("utf-8", errors="replace")
    except (urllib.error.URLError, urllib.error.HTTPError, TimeoutError, OSError) as exc:
        print(f"[warn] failed to fetch text {url}: {exc}", file=sys.stderr)
        return None


class GitHubClient:
    """Thin cached wrapper over GitHub REST API endpoints."""

    def __init__(self) -> None:
        self._repo_cache: Dict[str, Optional[Dict[str, Any]]] = {}

    def get_repo(self, owner: str, repo: str) -> Optional[Dict[str, Any]]:
        """Fetch repository metadata with in-memory caching."""
        key = f"{owner.lower()}/{repo.lower()}"
        if key not in self._repo_cache:
            url = f"https://api.github.com/repos/{urllib.parse.quote(owner)}/{urllib.parse.quote(repo)}"
            data = fetch_json(url)
            self._repo_cache[key] = data if isinstance(data, dict) else None
        return self._repo_cache[key]

    def get_stars_from_url(self, url: Optional[str]) -> int:
        """Resolve GitHub stargazers_count from a repository URL, or 0 if unavailable."""
        parsed = parse_github_owner_repo(url)
        if not parsed:
            return 0
        info = self.get_repo(parsed[0], parsed[1])
        if not info:
            return 0
        stars = info.get("stargazers_count", 0)
        return int(stars) if isinstance(stars, int) and stars >= 0 else 0

    def list_tree_paths(self, owner: str, repo: str, branch: str) -> List[str]:
        """List repository file paths using Git Trees API, falling back to Contents API."""
        tree_url = (
            f"https://api.github.com/repos/{urllib.parse.quote(owner)}/{urllib.parse.quote(repo)}"
            f"/git/trees/{urllib.parse.quote(branch)}?recursive=1"
        )
        data = fetch_json(tree_url)
        if isinstance(data, dict) and isinstance(data.get("tree"), list):
            return [
                str(node.get("path", ""))
                for node in data["tree"]
                if isinstance(node, dict) and node.get("type") == "blob" and node.get("path")
            ]
        # Fallback to root + skills/ contents API if tree endpoint failed.
        paths: List[str] = []
        for sub in ("", "skills"):
            c_url = (
                f"https://api.github.com/repos/{urllib.parse.quote(owner)}/{urllib.parse.quote(repo)}"
                f"/contents/{sub}"
            ).rstrip("/")
            entries = fetch_json(c_url)
            if isinstance(entries, list):
                for item in entries:
                    if isinstance(item, dict) and item.get("path"):
                        paths.append(str(item["path"]))
        return paths


def infer_group(name: str, summary: str, path: str = "") -> str:
    """Classify a skill into a short uppercase category group."""
    haystack = f"{name} {summary} {path}".lower()
    for group, keywords in GROUP_KEYWORDS:
        if any(kw in haystack for kw in keywords):
            return group
    return "CODE"


def parse_skill_frontmatter(raw_text: Optional[str]) -> Tuple[Optional[str], Optional[str]]:
    """Extract optional (name, description) from SKILL.md YAML frontmatter."""
    if not raw_text:
        return None, None
    lines = raw_text.splitlines()
    if not lines or lines[0].strip() != "---":
        return None, None
    name: Optional[str] = None
    desc: Optional[str] = None
    for line in lines[1:40]:
        stripped = line.strip()
        if stripped == "---":
            break
        if stripped.startswith("name:") and name is None:
            name = stripped.split(":", 1)[1].strip().strip("\"'")
        elif stripped.startswith("description:") and desc is None:
            desc = stripped.split(":", 1)[1].strip().strip("\"'")
    return name or None, desc or None


def normalize_tags(raw_tags: Any, defaults: List[str]) -> List[str]:
    """Normalize a tag list to <= 5 deduplicated lowercase strings."""
    seen: set = set()
    result: List[str] = []
    candidates = list(raw_tags) if isinstance(raw_tags, list) else []
    candidates.extend(defaults)
    for tag in candidates:
        cleaned = slugify(str(tag))
        if cleaned and cleaned != "item" and cleaned not in seen:
            seen.add(cleaned)
            result.append(cleaned)
        if len(result) >= 5:
            break
    return result or ["agent"]


def extract_acp_command(entry: Dict[str, Any]) -> Tuple[str, List[str], str]:
    """Extract (binary, args, install_hint) from an ACP registry agent entry."""
    binary = str(entry.get("binary") or entry.get("command") or "").strip()
    args_raw = entry.get("args")
    args = [str(a) for a in args_raw] if isinstance(args_raw, list) else []

    dist = entry.get("distribution")
    if not binary and isinstance(dist, dict):
        if isinstance(dist.get("npx"), dict):
            pkg = str(dist["npx"].get("package") or "").strip()
            extra = dist["npx"].get("args")
            extra_args = [str(a) for a in extra] if isinstance(extra, list) else []
            if pkg:
                binary = "npx"
                args = ["-y", pkg] + extra_args
        elif isinstance(dist.get("uvx"), dict):
            pkg = str(dist["uvx"].get("package") or "").strip()
            extra = dist["uvx"].get("args")
            extra_args = [str(a) for a in extra] if isinstance(extra, list) else []
            if pkg:
                binary = "uvx"
                args = [pkg] + extra_args
        elif isinstance(dist.get("binary"), dict):
            for plat in dist["binary"].values():
                if isinstance(plat, dict) and plat.get("cmd"):
                    binary = str(plat["cmd"]).strip()
                    p_args = plat.get("args")
                    args = [str(a) for a in p_args] if isinstance(p_args, list) else []
                    break

    if not binary:
        binary = slugify(str(entry.get("id") or entry.get("name") or "acp-agent"))
    if not args:
        args = ["--acp"]

    hint = str(entry.get("install_hint") or "").strip()
    if not hint:
        hint = " ".join([binary] + args)
    return binary, args, hint


def fetch_acp_entries(gh: GitHubClient) -> List[Dict[str, Any]]:
    """Fetch and normalize ACP agents from the official ACP registry."""
    payload = fetch_json(ACP_REGISTRY_URL)
    if payload is None:
        return []

    if isinstance(payload, dict):
        raw_agents = payload.get("agents") or payload.get("items") or payload.get("entries") or []
    elif isinstance(payload, list):
        raw_agents = payload
    else:
        return []

    entries: List[Dict[str, Any]] = []
    for item in raw_agents:
        if not isinstance(item, dict):
            continue
        raw_id = str(item.get("id") or item.get("name") or "").strip()
        name = str(item.get("name") or raw_id).strip()
        if not raw_id or not name:
            continue

        repo_field = item.get("repository") or item.get("url") or item.get("homepage")
        if isinstance(repo_field, dict):
            url = str(repo_field.get("url") or "").strip()
        else:
            url = str(repo_field or "").strip()
        if not url.startswith("https://"):
            url = f"https://agentclientprotocol.com/registry/{slugify(raw_id)}"

        stars = gh.get_stars_from_url(url)
        binary, args, install_hint = extract_acp_command(item)
        summary = clean_summary(
            item.get("description") or item.get("summary"),
            fallback=f"{name} ACP coding agent.",
        )
        tags = normalize_tags(item.get("tags"), ["acp", slugify(raw_id)])

        entries.append(
            {
                "id": slugify(raw_id),
                "name": name,
                "stars": stars,
                "summary": summary,
                "url": url,
                "binary": binary,
                "args": args,
                "tags": tags,
                "install_hint": install_hint,
            }
        )
    return entries


def extract_mcp_command(server: Dict[str, Any], repo_slug: str) -> Tuple[str, List[str], str]:
    """Extract (command, args, install_hint) from an MCP registry server record."""
    packages = server.get("packages")
    if isinstance(packages, list):
        for pkg in packages:
            if not isinstance(pkg, dict):
                continue
            reg_type = str(pkg.get("registryType") or pkg.get("registry_name") or "").lower()
            ident = str(pkg.get("identifier") or pkg.get("name") or "").strip()
            if not ident:
                continue
            if reg_type in ("npm", "npmjs"):
                args = ["-y", ident]
                return "npx", args, f"npx -y {ident}"
            if reg_type in ("pypi", "pip"):
                return "uvx", [ident], f"uvx {ident}"
            if reg_type in ("oci", "docker"):
                args = ["run", "-i", "--rm", ident]
                return "docker", args, f"docker run -i --rm {ident}"

    pkg_name = repo_slug or slugify(str(server.get("name") or "mcp-server"))
    args = ["-y", pkg_name]
    return "npx", args, f"npx -y {pkg_name}"


def fetch_mcp_entries(gh: GitHubClient) -> List[Dict[str, Any]]:
    """Fetch MCP servers from official MCP Registry (up to 4 pages) + GitHub Search."""
    by_repo_or_id: Dict[str, Dict[str, Any]] = {}

    def record(entry: Dict[str, Any], repo_key: Optional[str]) -> None:
        dedupe_key = repo_key or entry["id"]
        existing = by_repo_or_id.get(dedupe_key)
        if existing is None:
            by_repo_or_id[dedupe_key] = entry
            return
        # Keep the richer command/args if one was inferred and take max stars.
        if entry["stars"] > existing["stars"]:
            existing["stars"] = entry["stars"]
        if existing["command"] == "npx" and existing["args"] == ["-y", existing["id"]] and entry["command"]:
            existing["command"] = entry["command"]
            existing["args"] = entry["args"]
            existing["install_hint"] = entry["install_hint"]

    # 1) Official MCP Registry (up to 4 pages, 30 per page -> ~120 entries).
    cursor: Optional[str] = None
    for _ in range(4):
        url = f"{MCP_REGISTRY_URL}?limit=30"
        if cursor:
            url += f"&cursor={urllib.parse.quote(cursor)}"
        payload = fetch_json(url)
        if not isinstance(payload, dict):
            break
        servers = payload.get("servers")
        if not isinstance(servers, list) or not servers:
            break

        for wrapper in servers:
            server = wrapper.get("server") if isinstance(wrapper, dict) and isinstance(wrapper.get("server"), dict) else wrapper
            if not isinstance(server, dict):
                continue
            raw_name = str(server.get("name") or "").strip()
            if not raw_name:
                continue
            repo_obj = server.get("repository")
            repo_url = ""
            if isinstance(repo_obj, dict):
                repo_url = str(repo_obj.get("url") or "").strip()
            elif isinstance(repo_obj, str):
                repo_url = repo_obj.strip()
            if not repo_url.startswith("https://"):
                repo_url = f"https://registry.modelcontextprotocol.io/servers/{urllib.parse.quote(raw_name)}"

            parsed_repo = parse_github_owner_repo(repo_url)
            repo_key = f"{parsed_repo[0].lower()}/{parsed_repo[1].lower()}" if parsed_repo else None
            entry_id = slugify(raw_name.split("/")[-1] if "/" in raw_name else raw_name)
            if parsed_repo:
                entry_id = slugify(f"{parsed_repo[0]}-{parsed_repo[1]}")

            stars = gh.get_stars_from_url(repo_url)
            command, args, install_hint = extract_mcp_command(server, raw_name)
            short_name = raw_name.split("/")[-1]
            summary = clean_summary(
                server.get("description"),
                fallback=f"MCP server for {short_name}.",
            )
            tags = normalize_tags(server.get("tags"), ["mcp", slugify(short_name)])
            record(
                {
                    "id": entry_id,
                    "name": short_name,
                    "stars": stars,
                    "summary": summary,
                    "url": repo_url,
                    "command": command,
                    "args": args,
                    "tags": tags,
                    "install_hint": install_hint,
                },
                repo_key,
            )

        meta = payload.get("metadata")
        next_cursor = meta.get("nextCursor") if isinstance(meta, dict) else None
        if not next_cursor or not isinstance(next_cursor, str):
            break
        cursor = next_cursor

    # 2) GitHub Search API for popular topic:mcp-server repositories.
    search_payload = fetch_json(GITHUB_MCP_SEARCH_URL)
    if isinstance(search_payload, dict) and isinstance(search_payload.get("items"), list):
        for repo in search_payload["items"]:
            if not isinstance(repo, dict):
                continue
            full_name = str(repo.get("full_name") or "").strip()
            html_url = str(repo.get("html_url") or "").strip()
            if not full_name or not html_url.startswith("https://"):
                continue
            repo_name = str(repo.get("name") or full_name.split("/")[-1])
            stars = int(repo.get("stargazers_count") or 0)
            summary = clean_summary(
                repo.get("description"),
                fallback=f"Community MCP server {full_name}.",
            )
            topics = repo.get("topics") if isinstance(repo.get("topics"), list) else []
            tags = normalize_tags(topics, ["mcp", slugify(repo_name)])
            entry_id = slugify(full_name.replace("/", "-"))
            record(
                {
                    "id": entry_id,
                    "name": repo_name,
                    "stars": stars,
                    "summary": summary,
                    "url": html_url,
                    "command": "npx",
                    "args": ["-y", repo_name],
                    "tags": tags,
                    "install_hint": f"See {html_url} for installation instructions",
                },
                full_name.lower(),
            )

    return list(by_repo_or_id.values())


def fetch_skills_entries(gh: GitHubClient) -> List[Dict[str, Any]]:
    """Fetch SKILL.md entries from curated repos + GitHub Search API."""
    entries: List[Dict[str, Any]] = []
    seen_ids: set = set()
    raw_fetches = 0
    max_raw_fetches = 45

    def add_skill(item: Dict[str, Any]) -> None:
        if item["id"] not in seen_ids:
            seen_ids.add(item["id"])
            entries.append(item)

    # 1) Curated repositories via GitHub Trees API.
    for full_name in CURATED_SKILL_REPOS:
        owner, repo = full_name.split("/", 1)
        info = gh.get_repo(owner, repo)
        if not info:
            continue
        stars = int(info.get("stargazers_count") or 0)
        branch = str(info.get("default_branch") or "main")
        repo_desc = str(info.get("description") or "")
        paths = gh.list_tree_paths(owner, repo, branch)
        skill_paths = [p for p in paths if p == "SKILL.md" or p.endswith("/SKILL.md")]

        for skill_path in skill_paths[:20]:
            parent = pathlib.PurePosixPath(skill_path).parent
            skill_name = parent.name if str(parent) not in ("", ".") else repo
            skill_id = slugify(f"{owner}-{skill_name}")
            if skill_id in seen_ids:
                skill_id = slugify(f"{owner}-{repo}-{skill_name}")

            raw_url = f"https://raw.githubusercontent.com/{owner}/{repo}/{branch}/{skill_path}"
            tree_url = (
                f"https://github.com/{owner}/{repo}/tree/{branch}/{parent}"
                if str(parent) not in ("", ".")
                else f"https://github.com/{owner}/{repo}"
            )

            fm_name, fm_desc = (None, None)
            if raw_fetches < max_raw_fetches:
                raw_fetches += 1
                fm_name, fm_desc = parse_skill_frontmatter(fetch_text_prefix(raw_url))

            display_name = fm_name or skill_name
            summary = clean_summary(
                fm_desc or repo_desc,
                fallback=f"Agent skill {display_name} from {full_name}.",
            )
            group = infer_group(display_name, summary, skill_path)
            tags = normalize_tags([owner, group.lower(), slugify(display_name)], ["skills"])

            add_skill(
                {
                    "id": skill_id,
                    "name": display_name,
                    "stars": stars,
                    "summary": summary,
                    "url": tree_url,
                    "raw_url": raw_url,
                    "group": group,
                    "tags": tags,
                    "install_hint": f"Install to ~/.config/m-agi/skills/{group}/{slugify(display_name)}/SKILL.md",
                }
            )

    # 2) GitHub Search API for popular agent-skills / claude-skills repositories.
    search_payload = fetch_json(GITHUB_SKILLS_SEARCH_URL)
    if isinstance(search_payload, dict) and isinstance(search_payload.get("items"), list):
        for repo_obj in search_payload["items"]:
            if not isinstance(repo_obj, dict):
                continue
            full_name = str(repo_obj.get("full_name") or "").strip()
            html_url = str(repo_obj.get("html_url") or "").strip()
            if not full_name or not html_url.startswith("https://"):
                continue
            owner, repo = full_name.split("/", 1)
            branch = str(repo_obj.get("default_branch") or "main")
            stars = int(repo_obj.get("stargazers_count") or 0)
            summary = clean_summary(
                repo_obj.get("description"),
                fallback=f"Agent skills repository {full_name}.",
            )
            group = infer_group(repo, summary)
            topics = repo_obj.get("topics") if isinstance(repo_obj.get("topics"), list) else []
            tags = normalize_tags(topics, [owner, group.lower()])
            add_skill(
                {
                    "id": slugify(full_name.replace("/", "-")),
                    "name": repo,
                    "stars": stars,
                    "summary": summary,
                    "url": html_url,
                    "raw_url": f"https://raw.githubusercontent.com/{owner}/{repo}/{branch}/SKILL.md",
                    "group": group,
                    "tags": tags,
                    "install_hint": f"Browse and install skills from {html_url}",
                }
            )

    return entries


def finalize_category(
    fetched: List[Dict[str, Any]],
    baseline: List[Dict[str, Any]],
) -> List[Dict[str, Any]]:
    """Merge baseline fallback, deduplicate by id, sort, and cap at 80."""
    if not fetched:
        source = list(baseline)
    else:
        baseline_stars = {
            str(item.get("id")): int(item.get("stars", 0))
            for item in baseline
            if isinstance(item, dict) and item.get("id") and isinstance(item.get("stars"), int)
        }
        source = []
        for item in fetched:
            copy = dict(item)
            if copy.get("stars", 0) == 0 and copy.get("id") in baseline_stars:
                copy["stars"] = baseline_stars[copy["id"]]
            copy["summary"] = clean_summary(copy.get("summary"))
            source.append(copy)

    deduped: Dict[str, Dict[str, Any]] = {}
    for item in source:
        item_id = str(item.get("id") or "").strip()
        if item_id and item_id not in deduped:
            deduped[item_id] = item

    sorted_items = sorted(
        deduped.values(),
        key=lambda x: (-int(x.get("stars", 0)), str(x.get("name", "")).lower()),
    )
    return sorted_items[:MAX_ITEMS_PER_CATEGORY]


def load_baseline(path: pathlib.Path) -> Dict[str, List[Dict[str, Any]]]:
    """Load existing registry JSON as a category baseline if present and valid."""
    empty: Dict[str, List[Dict[str, Any]]] = {"skills": [], "mcp": [], "acp": []}
    if not path.is_file():
        return empty
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return empty
    if not isinstance(data, dict):
        return empty
    return {
        cat: [x for x in data.get(cat, []) if isinstance(x, dict)]
        if isinstance(data.get(cat), list)
        else []
        for cat in ("skills", "mcp", "acp")
    }


def validate_registry(data: Any) -> List[str]:
    """Validate an in-memory registry object against schema_version=1 rules."""
    errors: List[str] = []
    if not isinstance(data, dict):
        return ["Root must be a JSON object"]

    if data.get("schema_version") != SCHEMA_VERSION or isinstance(data.get("schema_version"), bool):
        errors.append(f"schema_version must equal {SCHEMA_VERSION}")

    updated_at = data.get("updated_at")
    if not isinstance(updated_at, str) or not re.match(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$", updated_at):
        errors.append("updated_at must be an ISO-8601 UTC timestamp like 2026-12-28T04:00:00Z")

    category_specs: Dict[str, Tuple[str, ...]] = {
        "skills": ("raw_url", "group"),
        "mcp": ("command", "args"),
        "acp": ("binary", "args"),
    }

    for cat, extra_fields in category_specs.items():
        items = data.get(cat)
        if not isinstance(items, list):
            errors.append(f"'{cat}' must be a list")
            continue
        if len(items) > MAX_ITEMS_PER_CATEGORY:
            errors.append(f"'{cat}' exceeds max {MAX_ITEMS_PER_CATEGORY} items ({len(items)})")

        seen_ids: set = set()
        prev_sort_key: Optional[Tuple[int, str]] = None

        for idx, item in enumerate(items):
            prefix = f"{cat}[{idx}]"
            if not isinstance(item, dict):
                errors.append(f"{prefix} must be an object")
                continue

            item_id = item.get("id")
            if not isinstance(item_id, str) or not item_id.strip():
                errors.append(f"{prefix}.id must be a non-empty string")
            elif item_id in seen_ids:
                errors.append(f"{prefix}.id duplicate '{item_id}'")
            else:
                seen_ids.add(item_id)

            name = item.get("name")
            if not isinstance(name, str) or not name.strip():
                errors.append(f"{prefix}.name must be a non-empty string")

            stars = item.get("stars")
            if not isinstance(stars, int) or isinstance(stars, bool) or stars < 0:
                errors.append(f"{prefix}.stars must be a non-negative integer")

            summary = item.get("summary")
            if not isinstance(summary, str) or not summary.strip():
                errors.append(f"{prefix}.summary must be a non-empty string")
            else:
                if "\n" in summary or "\r" in summary:
                    errors.append(f"{prefix}.summary must be a single line")
                if len(summary) > MAX_SUMMARY_LEN:
                    errors.append(f"{prefix}.summary exceeds {MAX_SUMMARY_LEN} chars ({len(summary)})")

            url = item.get("url")
            if not isinstance(url, str) or not url.startswith("https://"):
                errors.append(f"{prefix}.url must start with https://")

            tags = item.get("tags")
            if not isinstance(tags, list) or not all(isinstance(t, str) and t.strip() for t in tags):
                errors.append(f"{prefix}.tags must be a list of non-empty strings")

            hint = item.get("install_hint")
            if not isinstance(hint, str) or not hint.strip():
                errors.append(f"{prefix}.install_hint must be a non-empty string")

            for field in extra_fields:
                val = item.get(field)
                if field == "raw_url":
                    if not isinstance(val, str) or not val.startswith("https://"):
                        errors.append(f"{prefix}.raw_url must start with https://")
                elif field == "args":
                    if not isinstance(val, list) or not all(isinstance(a, str) for a in val):
                        errors.append(f"{prefix}.args must be a list of strings")
                else:
                    if not isinstance(val, str) or not val.strip():
                        errors.append(f"{prefix}.{field} must be a non-empty string")

            if isinstance(stars, int) and not isinstance(stars, bool) and isinstance(name, str):
                cur_sort_key = (-stars, name.lower())
                if prev_sort_key is not None and cur_sort_key < prev_sort_key:
                    errors.append(f"{prefix} is not sorted by (-stars, name.lower())")
                prev_sort_key = cur_sort_key

    return errors


def validate_file(path: pathlib.Path) -> int:
    """Validate a registry JSON file offline and return process exit code."""
    if not path.is_file():
        print(f"[error] file not found: {path}", file=sys.stderr)
        return 1
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        print(f"[error] failed to parse JSON in {path}: {exc}", file=sys.stderr)
        return 1

    errors = validate_registry(data)
    if errors:
        for err in errors:
            print(f"[error] {err}", file=sys.stderr)
        return 1

    counts = {cat: len(data[cat]) for cat in ("skills", "mcp", "acp")}
    print(
        f"[ok] {path} valid (schema_version={data['schema_version']}, "
        f"skills={counts['skills']}, mcp={counts['mcp']}, acp={counts['acp']})"
    )
    return 0


def parse_args(argv: Optional[List[str]] = None) -> argparse.Namespace:
    """Parse CLI arguments."""
    parser = argparse.ArgumentParser(description="Update or validate m-agi catalog/registry.json")
    parser.add_argument(
        "--output",
        default="catalog/registry.json",
        help="Target output JSON path (default: catalog/registry.json)",
    )
    parser.add_argument(
        "--validate",
        metavar="PATH",
        help="Validate an existing registry JSON file offline without network calls",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Run fetch/merge/validation without writing --output",
    )
    return parser.parse_args(argv)


def main(argv: Optional[List[str]] = None) -> int:
    """CLI entry point."""
    args = parse_args(argv)
    if args.validate:
        return validate_file(pathlib.Path(args.validate))

    output_path = pathlib.Path(args.output)
    baseline = load_baseline(output_path)
    gh = GitHubClient()

    skills = finalize_category(fetch_skills_entries(gh), baseline["skills"])
    mcp = finalize_category(fetch_mcp_entries(gh), baseline["mcp"])
    acp = finalize_category(fetch_acp_entries(gh), baseline["acp"])

    registry: Dict[str, Any] = {
        "schema_version": SCHEMA_VERSION,
        "updated_at": utc_now_iso(),
        "skills": skills,
        "mcp": mcp,
        "acp": acp,
    }

    errors = validate_registry(registry)
    if errors:
        for err in errors:
            print(f"[error] generated registry invalid: {err}", file=sys.stderr)
        return 1

    summary_msg = (
        f"skills={len(skills)}, mcp={len(mcp)}, acp={len(acp)} "
        f"(updated_at={registry['updated_at']})"
    )
    if args.dry_run:
        print(f"[dry-run] {summary_msg}")
        return 0

    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_text(json.dumps(registry, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"[ok] wrote {output_path}: {summary_msg}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
