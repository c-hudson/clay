#!/usr/bin/env python3
"""Builds clay-documentation.pdf, the short guide to Clay's basics, from docs/guide/.

    docs/guide/build.py            build the PDF (replaces ../../clay-documentation.pdf)
    docs/guide/build.py --check    say whether the PDF was built from the present source
    docs/guide/build.py --html F   also keep the page Chrome printed, as file F
    docs/guide/build.py --draft F  print to file F and stop: no checks, nothing replaced

The source is the chapters (NN-*.md, in order), guide.css and images/. The PDF is printed
by headless Chrome, twice: the contents page needs each heading's page number, which is
only known once the document has been laid out.

The build refuses to replace the PDF when the result breaks one of the guide's rules: more
than 30 pages, a contents page that is not exactly one page, a missing picture, a link
with no target, a font that isn't embedded, or an address or host name in the text that
isn't one of the made-up ones.

Needs: python3 with markdown_it, google-chrome, and poppler's pdfinfo/pdftotext/pdffonts.
"""
import datetime
import hashlib
import html
import os
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
PDF = os.path.join(ROOT, "clay-documentation.pdf")
STAMP = os.path.join(HERE, "guide.stamp")
MAX_PAGES = 30
TITLE = "Clay User Guide"

# Addresses and host names the text may hold: the documentation ranges, the guide's own
# examples, and the project's real addresses. Anything else is a leak from the machine
# that took a picture or built the PDF.
IP_OK = re.compile(r"^(192\.168\.1\.\d+|203\.0\.113\.\d+|127\.0\.0\.1|0\.0\.0\.0)$")
HOSTS_OK = {"teenymush.dynu.net", "github.com", "stonebridge.example", "lantern.example",
            "oldharbor.example", "checkip.amazonaws.com"}


def fail(message):
    sys.exit(f"build.py: {message}")


def chapters():
    names = sorted(n for n in os.listdir(HERE) if re.match(r"\d\d-.*\.md$", n))
    if not names:
        fail("no chapters (NN-*.md) in docs/guide")
    return names


def source_files():
    """Every file the PDF is made from, as paths relative to docs/guide, sorted."""
    files = chapters() + ["guide.css", "build.py"]
    files += ["images/" + n for n in os.listdir(os.path.join(HERE, "images"))]
    return sorted(files)


def source_hash():
    """SHA-256 over each file's path, a NUL, and its bytes. src/tests.rs computes the same."""
    h = hashlib.sha256()
    for rel in source_files():
        h.update(rel.encode())
        h.update(b"\0")
        with open(os.path.join(HERE, rel), "rb") as f:
            h.update(f.read())
    return h.hexdigest()


def version():
    with open(os.path.join(ROOT, "Cargo.toml")) as f:
        m = re.search(r'^version = "([^"]+)"', f.read(), re.M)
    return m.group(1) if m else fail("no version in Cargo.toml")


def run(*cmd):
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        fail(f"{cmd[0]} failed: {r.stderr.strip()[-400:]}")
    return r.stdout


# ---- markdown -> html --------------------------------------------------------------

ASIDES = {"In a terminal:": "terminal", "Tip:": "tip", "Note:": "note"}


def render_body():
    """The chapters as HTML, and the headings for the contents: (level, id, text)."""
    from markdown_it import MarkdownIt

    md = MarkdownIt("commonmark", {"html": True}).enable("table")
    parts, headings = [], []
    for number, name in enumerate(chapters(), 1):
        with open(os.path.join(HERE, name), encoding="utf-8") as f:
            text = f.read()
        if not text.startswith("# "):
            fail(f"{name} must start with its '# Title' line")
        out = md.render(text)
        section = [0]

        def heading(m, number=number, section=section, name=name):
            level, inner = int(m.group(1)), m.group(2)
            plain = html.unescape(re.sub(r"<[^>]+>", "", inner))
            if level == 1:
                hid = f"ch-{number}"
                headings.append((1, hid, f"{number}", plain))
                return f'<h1 id="{hid}"><span class="num">{number}</span>{inner}</h1>'
            section[0] += 1
            hid = f"sec-{number}-{section[0]}"
            headings.append((2, hid, "", plain))
            return f'<h2 id="{hid}">{inner}</h2>'

        out = re.sub(r"<h([12])>(.*?)</h\1>", heading, out, flags=re.S)
        if re.search(r"<h[3-6]>", out):
            fail(f"{name}: only '#' and '##' headings are used in the guide")
        for label, cls in ASIDES.items():
            out = out.replace(f"<blockquote>\n<p><strong>{label}</strong>",
                              f'<blockquote class="aside {cls}">\n<p><strong>{label}</strong>')
        parts.append(f'<section class="chapter">\n{out}</section>')
    return "\n".join(parts), headings


def contents_html(headings, pages):
    rows = []
    for level, hid, num, text in headings:
        page = pages.get(hid, "00")
        cls = "toc-chapter" if level == 1 else "toc-section"
        label = f'<span class="toc-num">{num}</span>{html.escape(text)}' if level == 1 else html.escape(text)
        rows.append(f'<a class="{cls}" href="#{hid}"><span class="toc-text">{label}</span>'
                    f'<span class="toc-dots"></span><span class="toc-page">{page}</span></a>')
    return '<section class="contents" id="contents">\n<h1 class="plain">Contents</h1>\n<div class="toc">\n' \
        + "\n".join(rows) + "\n</div>\n</section>"


def cover_html():
    today = datetime.date.today()
    return f"""<section class="cover">
<img class="logo" src="../../clay2.png" alt="">
<div class="cover-title">Clay</div>
<div class="cover-subtitle">User Guide: the basics</div>
<div class="cover-list">Installing &middot; Worlds &middot; Connecting &middot; Actions &middot; Settings &middot; Remote access</div>
<div class="cover-foot">Written for Clay {version()} &middot; {today.strftime('%B %Y')}<br>
https://github.com/c-hudson/clay</div>
</section>"""


def page_html(body, headings, pages):
    with open(os.path.join(HERE, "guide.css"), encoding="utf-8") as f:
        css = f.read()
    return f"""<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<title>{TITLE}</title>
<base href="file://{HERE}/">
<style>
{css}
</style></head><body>
{cover_html()}
{contents_html(headings, pages)}
{body}
</body></html>
"""


# ---- checks on the source ----------------------------------------------------------

def check_links_and_images(page):
    ids = set(re.findall(r'\bid="([^"]+)"', page))
    for target in re.findall(r'href="#([^"]+)"', page):
        if target not in ids:
            fail(f"a link points at #{target}, which nothing is named")
    for src in re.findall(r'<img[^>]*\bsrc="([^"]+)"', page):
        if not os.path.exists(os.path.normpath(os.path.join(HERE, src))):
            fail(f"picture {src} does not exist (docs/guide/shots.sh makes them)")


# ---- chrome ------------------------------------------------------------------------

def print_pdf(page, work, name):
    src = os.path.join(work, name + ".html")
    out = os.path.join(work, name + ".pdf")
    with open(src, "w", encoding="utf-8") as f:
        f.write(page)
    chrome = shutil.which("google-chrome") or shutil.which("chromium") or shutil.which("chromium-browser")
    if not chrome:
        fail("google-chrome (or chromium) is needed to print the PDF")
    r = subprocess.run([chrome, "--headless", "--disable-gpu", "--no-sandbox",
                        f"--user-data-dir={os.path.join(work, 'chrome')}",
                        "--no-pdf-header-footer", "--generate-pdf-document-outline",
                        f"--print-to-pdf={out}", "file://" + src],
                       capture_output=True, text=True)
    if not os.path.exists(out):
        fail(f"Chrome printed nothing: {r.stderr.strip()[-400:]}")
    return out


def heading_pages(pdf):
    """Each named destination's page: Chrome writes one for every id a link points at."""
    pages = {}
    for line in run("pdfinfo", "-dests", pdf).splitlines():
        m = re.match(r'\s*(\d+)\s+\[.*\]\s+"([^"]+)"', line)
        if m:
            pages[m.group(2)] = int(m.group(1))
    return pages


def check_pdf(pdf, headings, pages):
    info = run("pdfinfo", pdf)
    count = int(re.search(r"^Pages:\s+(\d+)", info, re.M).group(1))
    if count > MAX_PAGES:
        fail(f"the guide is {count} pages; the limit is {MAX_PAGES}")
    if not re.search(r"^Page size:\s+612 x 792", info, re.M):
        fail("the pages are not US Letter")
    first = pages.get(headings[0][1])
    if first != 3:
        fail(f"the first chapter starts on page {first}: the cover and a one-page contents put it on 3")
    last_chapter = [h for h in headings if h[0] == 1][-1]
    if pages.get(last_chapter[1]) != count:
        fail(f"'{last_chapter[3]}' runs to {count - pages.get(last_chapter[1], count) + 1} pages; it is meant to be one")
    for level, hid, _, text in headings:
        if hid not in pages:
            fail(f"no page found for the heading '{text}'")
    for line in run("pdffonts", pdf).splitlines()[2:]:
        cols = line.split()
        if len(cols) >= 5 and "yes" not in cols[-5:-2][:1]:
            fail(f"a font is not embedded: {line.strip()}")
    text = run("pdftotext", "-layout", pdf, "-")
    for ip in set(re.findall(r"\b\d{1,3}(?:\.\d{1,3}){3}\b", text)):
        if not IP_OK.match(ip):
            fail(f"the text holds the address {ip}, which is not one of the guide's examples")
    for host in set(re.findall(r"\b(?:[a-z0-9-]+\.)+(?:net|com|org|example|io|dev)\b", text.lower())):
        if host not in HOSTS_OK:
            fail(f"the text holds the host name {host}, which is not one of the guide's examples")
    with open(pdf, "rb") as f:
        raw = f.read()
    for private in (os.path.expanduser("~"), os.uname().nodename):
        if private and private.encode() in raw:
            fail(f"the PDF holds '{private}', a name from this machine")
    return count


# ---- main --------------------------------------------------------------------------

def main():
    args = sys.argv[1:]
    if args == ["--check"]:
        want = source_hash()
        have = open(STAMP).read().split()[0] if os.path.exists(STAMP) else ""
        if want != have:
            fail("the guide's source has changed since clay-documentation.pdf was built: run docs/guide/build.py")
        print("clay-documentation.pdf matches docs/guide")
        return
    keep_html = args[1] if len(args) == 2 and args[0] == "--html" else None
    draft = args[1] if len(args) == 2 and args[0] == "--draft" else None
    if args and not keep_html and not draft:
        fail("usage: build.py [--check | --html <file> | --draft <file>]")

    body, headings = render_body()
    scratch = os.path.expanduser("~/.cache")
    work = tempfile.mkdtemp(prefix="clay-guide-", dir=scratch if os.path.isdir(scratch) else None)
    try:
        first = page_html(body, headings, {})
        check_links_and_images(first)
        pages = heading_pages(print_pdf(first, work, "pass1"))
        final = page_html(body, headings, pages)
        pdf = print_pdf(final, work, "pass2")
        if draft:
            shutil.copyfile(pdf, draft)
            print(f"draft: {draft}")
            return
        settled = heading_pages(pdf)
        if settled != pages:
            fail("writing the page numbers into the contents moved a heading; build again")
        count = check_pdf(pdf, headings, pages)
        if keep_html:
            shutil.copyfile(os.path.join(work, "pass2.html"), keep_html)
        shutil.copyfile(pdf, PDF + ".new")
        os.replace(PDF + ".new", PDF)
        with open(STAMP, "w") as f:
            f.write(source_hash() + "\n")
        print(f"clay-documentation.pdf: {count} pages, {os.path.getsize(PDF) // 1024} KB")
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
