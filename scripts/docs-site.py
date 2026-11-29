#!/usr/bin/env python3
"""Build Backstep's documentation site from the repository's Markdown.

The site is the README (as the front page), the guides and reference in
docs/, the architecture decisions in docs/adr/, the changelog and the
contributing guide, as plain HTML pages with a navigation sidebar: no
JavaScript, no external fonts or assets, nothing fetched.

While building, it checks the documentation itself, and fails on:
  - a link to a page or file that does not exist;
  - a link to a heading (#anchor) that is not in the page it points to;
  - a page in docs/ or docs/adr/ that is not in the navigation.
Links to other files in the repository (scripts, examples, sources) go to
them on GitHub.

It renders the subset of Markdown the documentation uses: headings,
paragraphs, lists (nested, ordered or not), fenced code, tables, block
quotes, rules, and inline code, emphasis, links and images. Python's
standard library only.

Usage: docs-site.py [--out DIR] [--self-test]
       (without --out it only checks)

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import html
import re
import shutil
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPO_URL = "https://github.com/mohammed-yassin/Backstep"

# The navigation: (section, [repository paths]); the ADRs are added in order.
NAV = [
    ("Start", ["README.md", "docs/GDB.md", "docs/QUERIES.md", "docs/MCP.md"]),
    ("Your firmware", ["docs/CUBEIDE.md", "docs/FREERTOS.md", "docs/FLIGHT.md", "docs/VSCODE.md", "docs/MKDBG.md"]),
    ("Reference", ["docs/ARCHITECTURE.md", "docs/TESTING.md", "docs/HARDWARE_VERIFICATION.md", "docs/ROADMAP.md",
                   "CHANGELOG.md", "CONTRIBUTING.md"]),
]


def pages() -> list[str]:
    adrs = sorted(str(p.relative_to(ROOT)) for p in (ROOT / "docs/adr").glob("*.md"))
    return [p for _, ps in NAV for p in ps] + adrs


def output_path(source: str) -> str:
    return "index.html" if source == "README.md" else source[:-3] + ".html"


# ---- Inline Markdown --------------------------------------------------------

def slug(text: str) -> str:
    """GitHub's heading anchors: lower case, punctuation dropped, spaces
    to hyphens."""
    text = re.sub(r"<[^>]+>", "", text).lower()
    return re.sub(r"[^\w\- ]", "", text, flags=re.UNICODE).replace(" ", "-")


def plain(md: str) -> str:
    """Heading text without Markdown: what GitHub makes the anchor from."""
    md = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", md)
    return md.replace("`", "").replace("**", "").replace("*", "")


class Page:
    """One Markdown file being rendered: where its links go, what anchors
    it has."""

    def __init__(self, source: str, site: set[str], problems: list[str]) -> None:
        self.source = source
        self.site = site
        self.problems = problems
        self.anchors: dict[str, int] = {}
        self.links: list[tuple[str, str]] = []  # (target page, anchor) to check
        self.images: set[str] = set()

    def anchor(self, text: str) -> str:
        base = slug(plain(text))
        n = self.anchors.get(base, 0)
        self.anchors[base] = n + 1
        return base if n == 0 else f"{base}-{n}"

    def href(self, target: str, image: bool = False) -> str:
        if re.match(r"^[a-z]+:", target):
            return target
        path, _, frag = target.partition("#")
        here = Path(self.source).parent
        if not path:
            self.links.append((self.source, frag))
            return "#" + frag
        resolved = (here / path).as_posix()
        resolved = str(Path(resolved)).replace("\\", "/")
        normal = Path(resolved)
        parts: list[str] = []
        for part in normal.parts:
            if part == "..":
                if not parts:
                    self.problems.append(f"{self.source}: link {target!r} leaves the repository")
                    return target
                parts.pop()
            elif part != ".":
                parts.append(part)
        rel = "/".join(parts)
        if rel in self.site:
            self.links.append((rel, frag))
            out = relative(output_path(self.source), output_path(rel))
            return out + (f"#{frag}" if frag else "")
        if not (ROOT / rel).exists():
            self.problems.append(f"{self.source}: link to {target!r}: no such file")
            return target
        if image:
            self.images.add(rel)
            return relative(output_path(self.source), rel)
        kind = "tree" if (ROOT / rel).is_dir() else "blob"
        return f"{REPO_URL}/{kind}/main/{rel}" + (f"#{frag}" if frag else "")

    def inline(self, text: str) -> str:
        codes: list[str] = []

        def keep(m: re.Match) -> str:
            codes.append(f"<code>{html.escape(m.group(2).strip() if m.group(2).strip() else m.group(2))}</code>")
            return f"\x00{len(codes) - 1}\x00"

        text = re.sub(r"(`+)(.+?)\1", keep, text)
        text = html.escape(text, quote=False)

        def image(m: re.Match) -> str:
            return f'<img src="{html.escape(self.href(html.unescape(m.group(2)), image=True))}" alt="{m.group(1)}">'

        def link(m: re.Match) -> str:
            return f'<a href="{html.escape(self.href(html.unescape(m.group(2))))}">{m.group(1)}</a>'

        text = re.sub(r"!\[([^\]]*)\]\(([^)\s]+)\)", image, text)
        text = re.sub(r"\[((?:[^\[\]]|\x00\d+\x00)+)\]\(([^)\s]+)\)", link, text)
        text = re.sub(r"&lt;(https?://[^&\s]+)&gt;", r'<a href="\1">\1</a>', text)
        text = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", text)
        text = re.sub(r"(?<![\w*])\*(?!\s)(.+?)(?<!\s)\*(?![\w*])", r"<em>\1</em>", text)
        return re.sub(r"\x00(\d+)\x00", lambda m: codes[int(m.group(1))], text)


def relative(from_file: str, to_file: str) -> str:
    depth = from_file.count("/")
    return "../" * depth + to_file


# ---- Blocks ------------------------------------------------------------------

LIST_ITEM = re.compile(r"^( *)([-*+]|\d+[.)])( +)(.*)$")


def indent(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def render(lines: list[str], page: Page, tight: bool = False) -> str:
    out: list[str] = []
    i = 0
    while i < len(lines):
        line = lines[i]
        stripped = line.strip()
        if not stripped:
            i += 1
            continue
        if stripped.startswith("<!--"):
            while "-->" not in lines[i]:
                i += 1
            i += 1
            continue
        fence = re.match(r"^ {0,3}(```+|~~~+)\s*([\w+-]*)", line)
        if fence:
            mark, lang = fence.group(1), fence.group(2)
            body = []
            i += 1
            while i < len(lines) and not lines[i].strip().startswith(mark):
                body.append(lines[i])
                i += 1
            i += 1
            cls = f' class="language-{lang}"' if lang else ""
            out.append(f"<pre><code{cls}>{html.escape(chr(10).join(body))}</code></pre>")
            continue
        heading = re.match(r"^(#{1,6})\s+(.*?)\s*#*$", stripped)
        if heading:
            n, text = len(heading.group(1)), heading.group(2)
            out.append(f'<h{n} id="{page.anchor(text)}">{page.inline(text)}</h{n}>')
            i += 1
            continue
        if re.match(r"^(-{3,}|\*{3,})$", stripped):
            out.append("<hr>")
            i += 1
            continue
        if stripped.startswith(">"):
            quote = []
            while i < len(lines) and lines[i].strip().startswith(">"):
                quote.append(re.sub(r"^\s*> ?", "", lines[i]))
                i += 1
            out.append(f"<blockquote>{render(quote, page)}</blockquote>")
            continue
        if stripped.startswith("|") and i + 1 < len(lines) and re.match(r"^\s*\|[\s:|-]+\|\s*$", lines[i + 1]):
            rows = []
            while i < len(lines) and lines[i].strip().startswith("|"):
                rows.append(lines[i])
                i += 1
            out.append(table(rows, page))
            continue
        item = LIST_ITEM.match(line)
        if item:
            i, block = list_block(lines, i, page)
            out.append(block)
            continue
        para = []
        while i < len(lines) and lines[i].strip() and not starts_block(lines, i):
            para.append(lines[i].strip())
            i += 1
        text = page.inline(" ".join(para))
        out.append(text if tight else f"<p>{text}</p>")
    return "\n".join(out)


def starts_block(lines: list[str], i: int) -> bool:
    s = lines[i].strip()
    return bool(re.match(r"^(#{1,6}\s|```|~~~|>|<!--)", s) or LIST_ITEM.match(lines[i])
                or (s.startswith("|") and i + 1 < len(lines) and re.match(r"^\s*\|[\s:|-]+\|\s*$", lines[i + 1])))


def list_block(lines: list[str], i: int, page: Page) -> tuple[int, str]:
    first = LIST_ITEM.match(lines[i])
    assert first
    base = len(first.group(1))
    ordered = first.group(2)[0].isdigit()
    items: list[list[str]] = []
    loose = False
    while i < len(lines):
        m = LIST_ITEM.match(lines[i])
        if m and len(m.group(1)) == base and m.group(2)[0].isdigit() == ordered:
            content = len(m.group(1)) + len(m.group(2)) + len(m.group(3))
            items.append([m.group(4)])
            i += 1
            while i < len(lines):
                line = lines[i]
                if not line.strip():
                    # A blank line: the list goes on if what follows is
                    # indented into the item or is the next item.
                    nxt = next((j for j in range(i, len(lines)) if lines[j].strip()), None)
                    if nxt is None:
                        i = len(lines)
                        break
                    m2 = LIST_ITEM.match(lines[nxt])
                    if indent(lines[nxt]) >= content:
                        items[-1].append("")
                        loose = True
                        i += 1
                        continue
                    if m2 and len(m2.group(1)) == base:
                        loose = True
                        i = nxt
                    break
                if indent(line) >= content:
                    items[-1].append(line[content:])
                elif LIST_ITEM.match(line) or starts_block(lines, i):
                    break
                else:
                    items[-1].append(line.strip())  # a lazy continuation
                i += 1
        else:
            break
    tag = "ol" if ordered else "ul"
    start = ""
    if ordered and not first.group(2).startswith("1"):
        start = f' start="{int(first.group(2)[:-1])}"'
    body = "".join(f"<li>{render(it, page, tight=not loose)}</li>" for it in items)
    return i, f"<{tag}{start}>{body}</{tag}>"


def table(rows: list[str], page: Page) -> str:
    def cells(row: str) -> list[str]:
        row = row.strip().strip("|")
        return [c.strip() for c in re.split(r"(?<!\\)\|", row)]

    head = cells(rows[0])
    align = []
    for c in cells(rows[1]):
        a = "center" if c.startswith(":") and c.endswith(":") else "right" if c.endswith(":") else ""
        align.append(f' style="text-align:{a}"' if a else "")
    th = "".join(f"<th{align[k] if k < len(align) else ''}>{page.inline(c)}</th>" for k, c in enumerate(head))
    body = "".join(
        "<tr>" + "".join(f"<td{align[k] if k < len(align) else ''}>{page.inline(c.replace(chr(92) + '|', '|'))}</td>"
                         for k, c in enumerate(cells(r))) + "</tr>"
        for r in rows[2:])
    return f"<table><thead><tr>{th}</tr></thead><tbody>{body}</tbody></table>"


# ---- The site ---------------------------------------------------------------

CSS = """
body{margin:0;font:16px/1.6 system-ui,-apple-system,"Segoe UI",sans-serif;color:#1f2328;background:#fff}
nav{position:fixed;top:0;bottom:0;left:0;width:250px;overflow-y:auto;padding:20px;background:#f6f8fa;
border-right:1px solid #d0d7de;box-sizing:border-box;font-size:14px}
nav h2{font-size:12px;text-transform:uppercase;letter-spacing:.05em;color:#59636e;margin:18px 0 6px}
nav a{display:block;color:#1f2328;text-decoration:none;padding:2px 0}
nav a.here{font-weight:600;color:#0969da}
nav .brand{font-size:20px;font-weight:700;margin-bottom:8px}
main{margin-left:250px;padding:24px 48px;max-width:860px}
a{color:#0969da}
pre{background:#f6f8fa;padding:12px 16px;overflow-x:auto;border-radius:6px;font-size:13px;line-height:1.45}
code{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:85%;
background:#eff1f3;padding:.15em .3em;border-radius:4px}
pre code{background:none;padding:0;font-size:inherit}
table{border-collapse:collapse;margin:16px 0;display:block;overflow-x:auto}
th,td{border:1px solid #d0d7de;padding:6px 12px;vertical-align:top}
th{background:#f6f8fa}
blockquote{margin:0;padding:0 1em;color:#59636e;border-left:4px solid #d0d7de}
img{max-width:100%}
h1,h2{border-bottom:1px solid #d8dee4;padding-bottom:.3em}
@media (max-width:800px){nav{position:static;width:auto;border-right:none}main{margin-left:0;padding:16px}}
"""


def title_of(md: str, source: str) -> str:
    m = re.search(r"^# (.+)$", md, re.MULTILINE)
    return plain(m.group(1)) if m else source


def build(out: Path | None) -> list[str]:
    problems: list[str] = []
    all_pages = pages()
    site = set(all_pages)
    for p in sorted((ROOT / "docs").glob("*.md")) + sorted((ROOT / "docs/adr").glob("*.md")):
        rel = str(p.relative_to(ROOT))
        if rel not in site:
            problems.append(f"{rel} is not in the site's navigation (scripts/docs-site.py NAV)")
    titles = {p: title_of((ROOT / p).read_text(), p) for p in all_pages}
    rendered: dict[str, tuple[Page, str]] = {}
    for source in all_pages:
        page = Page(source, site, problems)
        body = render((ROOT / source).read_text().splitlines(), page)
        rendered[source] = (page, body)
    # Every link to a heading must find it.
    for source, (page, _) in rendered.items():
        for target, frag in page.links:
            if frag and frag not in rendered[target][0].anchors and not re.match(r"^L\d+", frag):
                anchors = rendered[target][0].anchors
                close = [a for a in anchors if frag.split("-")[0] in a][:3]
                problems.append(f"{source}: link to {target}#{frag}: no such heading" +
                                (f" (perhaps {close})" if close else ""))
    if out is None:
        return problems
    if out.exists():
        shutil.rmtree(out)
    adrs = [p for p in all_pages if p.startswith("docs/adr/")]
    for source, (page, body) in rendered.items():
        here = output_path(source)
        nav = [f'<div class="brand"><a href="{relative(here, "index.html")}">Backstep</a></div>']
        for section, items in [*NAV, ("Design decisions", adrs)]:
            nav.append(f"<h2>{section}</h2>")
            for item in items:
                label = "Overview" if item == "README.md" else titles[item].removeprefix("ADR ")
                cls = ' class="here"' if item == source else ""
                nav.append(f'<a{cls} href="{relative(here, output_path(item))}">{html.escape(label)}</a>')
        nav.append(f'<h2>Source</h2><a href="{REPO_URL}">GitHub</a>')
        doc = (f'<!DOCTYPE html>\n<html lang="en"><head><meta charset="utf-8">'
               f'<meta name="viewport" content="width=device-width, initial-scale=1">'
               f"<title>{html.escape(titles[source])} - Backstep</title><style>{CSS}</style></head>"
               f"<body><nav>{''.join(nav)}</nav><main>{body}"
               f'<hr><p><a href="{REPO_URL}/blob/main/{source}">This page on GitHub</a></p></main></body></html>\n')
        path = out / here
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(doc)
        for image in page.images:
            (out / image).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / image, out / image)
    return problems


def self_test() -> list[str]:
    problems: list[str] = []
    cases = [
        ("# A `b` c", '<h1 id="a-b-c">A <code>b</code> c</h1>'),
        ("Text with **bold**, *em*, `a*b*c` and g_rx_len.", ("<p>Text with <strong>bold</strong>, <em>em</em>, "
                                                              "<code>a*b*c</code> and g_rx_len.</p>")),
        ("- one\n- two\n  - nested\n- three", "<ul><li>one</li><li>two\n<ul><li>nested</li></ul></li><li>three</li></ul>"),
        ("1. a\n   wrapped\n2. b", "<ol><li>a wrapped</li><li>b</li></ol>"),
        ("3. c", '<ol start="3"><li>c</li></ol>'),
        ("| A | B |\n|---|--:|\n| `x\\|y` | 2 |", ('<table><thead><tr><th>A</th><th style="text-align:right">B</th>'
                                               '</tr></thead><tbody><tr><td><code>x|y</code></td>'
                                               '<td style="text-align:right">2</td></tr></tbody></table>')),
        ("```c\nint a < b;\n```", '<pre><code class="language-c">int a &lt; b;</code></pre>'),
        ("> quoted **text**", "<blockquote><p>quoted <strong>text</strong></p></blockquote>"),
        ("[x](https://e.org/a_b) <https://e.org>", ('<p><a href="https://e.org/a_b">x</a> '
                                                     '<a href="https://e.org">https://e.org</a></p>')),
        ("<!-- hidden -->\ntext", "<p>text</p>"),
        ("- a\n\n- b", "<ul><li><p>a</p></li><li><p>b</p></li></ul>"),
    ]
    for md, want in cases:
        got = render(md.splitlines(), Page("docs/X.md", set(), problems))
        if got != want:
            problems.append(f"self-test: {md!r}\n  got  {got}\n  want {want}")
    page = Page("docs/X.md", {"docs/X.md", "README.md"}, problems)
    links = [
        ("[r](../README.md#install)", '<a href="../index.html#install">r</a>'),
        ("[s](../scripts/ci.sh)", f'<a href="{REPO_URL}/blob/main/scripts/ci.sh">s</a>'),
        ("[d](adr/)", f'<a href="{REPO_URL}/tree/main/docs/adr">d</a>'),
    ]
    for md, want in links:
        if want not in page.inline(md):
            problems.append(f"self-test: {md!r} gives {page.inline(md)!r}")
    # Broken links are found: a missing file, a missing heading.
    found: list[str] = []
    broken = Page("docs/X.md", {"docs/X.md"}, found)
    broken.inline("[a](NOPE.md) [b](#nowhere)")
    if not any("no such file" in f for f in found) or broken.links != [("docs/X.md", "nowhere")]:
        problems.append(f"self-test: broken links not reported: {found} {broken.links}")
    if slug("ADR 0017: mkdbg incident bundles") != "adr-0017-mkdbg-incident-bundles":
        problems.append("self-test: slug")
    if slug(plain("Quick start: a first replay in 5 minutes")) != "quick-start-a-first-replay-in-5-minutes":
        problems.append("self-test: slug of a heading with a colon")
    return problems


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", type=Path, help="write the site here")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    problems = self_test()
    if args.self_test:
        print("\n".join(problems) or "docs-site: self-test PASS")
        return 1 if problems else 0
    with tempfile.TemporaryDirectory() as tmp:
        out = args.out or Path(tmp) / "site"
        problems += build(out)
        n = len(list(out.rglob("*.html")))
    for p in problems:
        print(f"FAIL {p}")
    print(f"docs-site: {n} pages, {len(problems)} problems" + (f", written to {args.out}" if args.out else ""))
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
