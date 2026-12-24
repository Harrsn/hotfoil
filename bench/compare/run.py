#!/usr/bin/env python3
"""Compares HotFoil with Hugo and Zola on the same site.

Writes the site in each tool's own format, checks that they all render the same
text and links, then times them. Only the standard library is needed.

    bench/compare/run.py --hotfoil target/release/hotfoil --hugo hugo --zola zola
"""

import argparse
import html.parser
import os
import pathlib
import platform
import random
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

WORDS = (
    "harbor rope knot tide coffee paper lantern river stone window market bread "
    "signal copper garden winter engine letter bridge cotton"
).split()

STYLE = "body{margin:2rem auto;max-width:40rem;font-family:system-ui}a{color:#b3411e}"


def posts(count):
    """The content: a title, a date and Markdown for each post."""
    rng = random.Random(1)

    def sentence():
        words = [rng.choice(WORDS) for _ in range(rng.randint(8, 16))]
        words[3] = f"*{words[3]}*"
        words[5] = f"**{words[5]}**"
        return " ".join(words).capitalize() + "."

    for n in range(count):
        parts = []
        for section in range(4):
            parts.append(f"## Section {section + 1} of post {n}")
            for _ in range(3):
                parts.append(" ".join(sentence() for _ in range(4)))
            parts.append("\n".join(f"- {sentence()}" for _ in range(4)))
            parts.append(f"See [the next one](/blog/post-{(n + 1) % count}/) & more.")
        parts.append("```\nlet x = \"<tag>\" & y;\n```")
        date = f"{2000 + n // 336:04}-{n // 28 % 12 + 1:02}-{n % 28 + 1:02}"
        yield f"post-{n}", f"Post {n} & friends", date, "\n\n".join(parts) + "\n"


def write(root, files):
    for path, text in files.items():
        path = root / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")


def hotfoil_site(root, content):
    files = {
        "components/post.foil": """\
@props
  title: string
  date: string
@style global
  body
    margin: 2rem auto
    max-width: 40rem
    font-family: system-ui
  a
    color: #b3411e
header
  a href=/ "Home"
main
  h1 "{title}"
  time "{date}"
  @slot
footer
  p "The end."
""",
        "pages/blog/index.foil": """\
@pages posts from "pages/blog"
@page
  title: Blog
main
  h1 "Blog"
  ul
    @for post in posts
      li
        a href="{post.url}/" "{post.title}"
""",
    }
    for name, title, date, text in content:
        front = f'title = "{title}"\ndate = {date}\nlayout = "components/post.foil"\n'
        files[f"pages/blog/{name}.md"] = f"+++\n{front}+++\n{text}"
    write(root, files)


def hugo_site(root, content):
    page = (
        '<!doctype html><html lang="en"><head><meta charset="utf-8">'
        "<title>{{ .Title }}</title><style>" + STYLE + "</style></head><body>"
    )
    files = {
        # Everything that the others do not do is off.
        "hugo.toml": """\
baseURL = "https://example.com/"
title = "Blog"
disableKinds = ["taxonomy", "term", "RSS", "sitemap", "robotsTXT", "404", "home"]
[markup.goldmark.extensions.typographer]
disable = true
[markup.highlight]
codeFences = false
""",
        "layouts/_default/single.html": page
        + '<header><a href="/">Home</a></header><main><h1>{{ .Title }}</h1>'
        '<time>{{ .Date.Format "2006-01-02" }}</time>{{ .Content }}</main>'
        "<footer><p>The end.</p></footer></body></html>",
        "layouts/_default/list.html": page
        + "<main><h1>{{ .Title }}</h1><ul>{{ range .Pages.ByDate.Reverse }}"
        '<li><a href="{{ .RelPermalink }}">{{ .Title }}</a></li>{{ end }}</ul></main></body></html>',
        "content/blog/_index.md": '+++\ntitle = "Blog"\n+++\n',
    }
    for name, title, date, text in content:
        files[f"content/blog/{name}.md"] = f'+++\ntitle = "{title}"\ndate = {date}\n+++\n{text}'
    write(root, files)


def zola_site(root, content):
    def page(title):
        return (
            '<!doctype html><html lang="en"><head><meta charset="utf-8">'
            f"<title>{{{{ {title} }}}}</title><style>{STYLE}</style></head><body>"
        )

    files = {
        "config.toml": """\
base_url = "https://example.com"
title = "Blog"
compile_sass = false
build_search_index = false
generate_sitemap = false
generate_robots_txt = false
generate_feeds = false
""",
        "templates/index.html": "",
        "templates/page.html": page("page.title")
        + '<header><a href="/">Home</a></header><main><h1>{{ page.title }}</h1>'
        "<time>{{ page.date }}</time>{{ page.content | safe }}</main>"
        "<footer><p>The end.</p></footer></body></html>",
        "templates/section.html": page("section.title")
        + "<main><h1>{{ section.title }}</h1><ul>{% for page in section.pages %}"
        '<li><a href="{{ page.path | safe }}">{{ page.title }}</a></li>{% endfor %}</ul></main></body></html>',
        "content/blog/_index.md": '+++\ntitle = "Blog"\nsort_by = "date"\n+++\n',
    }
    for name, title, date, text in content:
        files[f"content/blog/{name}.md"] = f'+++\ntitle = "{title}"\ndate = {date}\n+++\n{text}'
    write(root, files)


class Text(html.parser.HTMLParser):
    """The text, elements and link targets of a page, without the rest."""

    BLOCKS = {"h1", "h2", "p", "li", "a", "em", "strong", "pre", "code", "time", "main", "ul"}

    def __init__(self):
        super().__init__()
        self.found = []
        self.skip = False

    def handle_starttag(self, tag, attrs):
        self.skip = tag == "style"
        if tag in self.BLOCKS:
            self.found.append(f"<{tag}>")
        if tag == "a":
            self.found.append(dict(attrs)["href"])

    def handle_endtag(self, tag):
        self.skip = False

    def handle_data(self, data):
        if not self.skip and data.strip():
            self.found.append(" ".join(data.split()))


def extract(path):
    parser = Text()
    parser.feed(path.read_text(encoding="utf-8"))
    parser.close()
    # How text is cut into pieces around entities is up to each tool.
    return " ".join(parser.found)


def check_same(outputs, count):
    paths = ["blog/index.html"] + [f"blog/post-{n}/index.html" for n in range(count)]
    reference, *others = outputs.items()
    for path in paths:
        expected = extract(reference[1] / path)
        for name, output in others:
            found = extract(output / path)
            if found != expected:
                at = next(
                    (i for i, (a, b) in enumerate(zip(expected, found)) if a != b),
                    min(len(expected), len(found)),
                )
                sys.exit(
                    f"{path} differs between {reference[0]} and {name}:\n"
                    f"  {expected[max(0, at - 60):at + 60]!r}\n"
                    f"  {found[max(0, at - 60):at + 60]!r}"
                )
    print(f"All tools render the same content on {len(paths)} pages.\n", flush=True)


def run(command, cwd):
    result = subprocess.run(command, cwd=cwd, capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit(f"{' '.join(map(str, command))} failed:\n{result.stdout}{result.stderr}")


def measure(command, cwd, output, runs, cold):
    times = []
    for _ in range(runs):
        if cold:
            shutil.rmtree(output, ignore_errors=True)
            for cache in ("resources", ".hugo_build.lock", "cache"):
                shutil.rmtree(cwd / cache, ignore_errors=True)
        started = time.perf_counter()
        run(command, cwd)
        times.append((time.perf_counter() - started) * 1000)
    times.sort()
    # The value that at least 95% of the runs do not exceed.
    return statistics.median(times), times[max(0, -(-95 * len(times) // 100) - 1)]


def cpu():
    try:
        for line in pathlib.Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                return line.split(":", 1)[1].strip()
    except OSError:
        pass
    return platform.processor() or "unknown"


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--hotfoil", required=True)
    parser.add_argument("--hugo")
    parser.add_argument("--zola")
    parser.add_argument("--posts", type=int, default=1000)
    parser.add_argument("--runs", type=int, default=20)
    args = parser.parse_args()

    def tool(path):
        return pathlib.Path(shutil.which(path) or path).resolve()

    with tempfile.TemporaryDirectory() as directory:
        root = pathlib.Path(directory)
        tools = {}
        for name, binary, site, command in [
            ("HotFoil", args.hotfoil, hotfoil_site, ["build", ".", "--out", "out"]),
            ("Hugo", args.hugo, hugo_site, ["--destination", "out", "--quiet"]),
            ("Zola", args.zola, zola_site, ["build", "--output-dir", "out", "--force"]),
        ]:
            if not binary:
                continue
            cwd = root / name
            site(cwd, posts(args.posts))
            command = [tool(binary), *command]
            run(command, cwd)
            flag = "version" if name == "Hugo" else "--version"
            version = subprocess.check_output([command[0], flag], text=True).strip()
            tools[name] = (command, cwd, version)
        check_same({name: cwd / "out" for name, (_, cwd, _) in tools.items()}, args.posts)

        print(f"- {args.posts} posts and one list, {args.runs} runs each")
        print(f"- {cpu()}, {os.cpu_count()} cores, {platform.system()} {platform.release()}")
        for name, (command, _, version) in tools.items():
            arguments = " ".join(map(str, command[1:]))
            print(f"- {version.split(' BuildDate')[0]}: `{command[0].name} {arguments}`")
        print("\n| | Cold median | Cold p95 | Warm median | Warm p95 |\n|---|---|---|---|---|")
        for name, (command, cwd, _) in tools.items():
            cells = []
            for cold in (True, False):
                measured = measure(command, cwd, cwd / "out", args.runs, cold)
                cells += [f"{value:.0f} ms" for value in measured]
            print(f"| {name} | {' | '.join(cells)} |", flush=True)


main()
