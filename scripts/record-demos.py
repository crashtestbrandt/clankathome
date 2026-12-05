#!/usr/bin/env python3
"""Record the README's animated terminal examples.

    cargo build --release && python3 scripts/record-demos.py

Each recording is the real output of the real `clank` binary, replayed as an
animated SVG (no GIFs, no JavaScript; GitHub renders them inline).

So the recordings are reproducible and carry nobody's account details, the
commands run in a throwaway HOME with two stand-ins on PATH:

  gh      answers "who am I" with the login `ada`
  claude  reports a fixed subscription usage (31% of the week, 12% of 5 hours)

Everything else is clank doing what it does. Work comes from `clank demo`,
which simulates a project locally and never touches the network.
"""

import html
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "docs" / "demo"

# ------------------------------------------------------------------ fixtures

GH_SHIM = """#!/bin/sh
case "$*" in
  *"api -X GET user"*) echo '{"login":"ada"}' ;;
  *) echo "gh stand-in: unsupported: $*" >&2; exit 1 ;;
esac
"""

CLAUDE_SHIM = """#!/bin/sh
if [ "$1" = "--version" ]; then echo "2.1.332 (Claude Code)"; exit 0; fi
cat >/dev/null
now=$(date +%s)
printf '{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","isUsingOverage":false,"unifiedWindows":{"five_hour":{"utilization":0.12,"resetsAt":%s},"seven_day":{"utilization":0.31,"resetsAt":%s}}}}\\n' "$((now + 11400))" "$((now + 190000))"
printf '{"type":"result","subtype":"success","is_error":false,"result":"ok"}\\n'
"""


def find_clank():
    for profile in ("release", "debug"):
        exe = ROOT / "target" / profile / "clank"
        if exe.exists():
            return exe
    sys.exit("build clank first: cargo build --release")


class Stage:
    """A throwaway machine: its own HOME, PATH and working directory."""

    def __init__(self, tmp):
        self.home = tmp / "ada"
        self.project = tmp / "ada" / "code" / "greeter"
        bin_dir = tmp / "bin"
        for d in (self.home, self.project, bin_dir):
            d.mkdir(parents=True)
        for name, text in (("gh", GH_SHIM), ("claude", CLAUDE_SHIM)):
            (bin_dir / name).write_text(text)
            (bin_dir / name).chmod(0o755)
        shutil.copy(find_clank(), bin_dir / "clank")
        self.env = {
            "HOME": str(self.home),
            "PATH": f"{bin_dir}:/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin",
            "CLICOLOR_FORCE": "1",
            "COLORTERM": "truecolor",
            "TMPDIR": str(tmp),
            "LANG": "en_US.UTF-8",
            "TERM": "xterm-256color",
        }

    def run(self, command, cwd=None):
        """Run a shell command and return its output lines, colours included."""
        done = subprocess.run(
            command, shell=True, cwd=cwd or self.home, env=self.env, text=True,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
        return done.stdout.rstrip("\n").split("\n") if done.stdout.strip() else []


# ------------------------------------------------------------------ rendering

FG, BG, BAR = "#e6edf3", "#0d1117", "#161b22"
COLORS = {"31": "#ff7b72", "32": "#3fb950", "33": "#d29922", "34": "#58a6ff", "35": "#bc8cff", "36": "#39c5cf"}
FONT = "ui-monospace, SFMono-Regular, 'SF Mono', Menlo, Consolas, 'Liberation Mono', monospace"
SIZE, CHAR_W, LINE_H, PAD, TITLE_H = 13, 7.83, 19, 18, 34
COLS, MAX_ROWS = 96, 26
SGR = re.compile(r"\x1b\[([0-9;]*)m")


def cells(line):
    """Split an ANSI line into (character, style) cells, as a terminal would."""
    out, style, pos = [], (None, False, False), 0
    for m in SGR.finditer(line):
        out += [(ch, style) for ch in line[pos:m.start()]]
        pos = m.end()
        color, bold, dim = style
        rgb = re.fullmatch(r"38;2;(\d+);(\d+);(\d+)", m.group(1))
        for code in [] if rgb else (m.group(1) or "0").split(";"):
            if code in ("0", ""):
                color, bold, dim = None, False, False
            elif code == "1":
                bold = True
            elif code == "2":
                dim = True
            elif code in COLORS:
                color = COLORS[code]
        if rgb:
            color = "#%02x%02x%02x" % tuple(int(v) for v in rgb.groups())
        style = (color, bold, dim)
    out += [(ch, style) for ch in line[pos:]]
    return out


def wrap(row):
    """Soft-wrap a row of cells at COLS, keeping its indentation."""
    indent = next((i for i, (ch, _) in enumerate(row) if ch != " "), 0)
    rows = []
    while len(row) > COLS:
        cut = max((i for i in range(COLS, indent, -1) if row[i][0] == " "), default=COLS)
        rows.append(row[:cut])
        row = [(" ", (None, False, False))] * indent + row[cut:].copy()[1 if row[cut][0] == " " else 0:]
    rows.append(row)
    return rows


def tspans(row):
    """Group cells with the same style into <tspan>s."""
    parts, run, current = [], "", None
    for ch, style in row + [("", None)]:
        if style != current and run:
            color, bold, dim = current
            attrs = f' fill="{color}"' if color else ""
            attrs += ' font-weight="700"' if bold else ""
            attrs += ' fill-opacity="0.55"' if dim else ""
            parts.append(f"<tspan{attrs}>{html.escape(run)}</tspan>")
            run = ""
        current, run = style, run + ch
    return "".join(parts)


def pause_after(text):
    """How long a line stays on screen before the next: slower where work happens."""
    plain = SGR.sub("", text)
    if "is working on it" in plain:
        return 1.3
    if any(k in plain for k in ("claiming it", "preparing a clean", "checking what", "getting started")):
        return 0.4
    if not plain.strip():
        return 0.05
    return 0.085


def render(title, steps):
    """steps: [(command, output_lines)] -> an animated SVG string."""
    lines, t = [], 0.7  # each: (cells, appear_at, typed_until or None)
    for command, output in steps:
        typed = t + 0.3 + 0.045 * len(command)
        prompt = [("$", ("#ffb048", True, False)), (" ", (None, False, False))]
        lines.append((prompt + [(ch, (None, True, False)) for ch in command], t, typed))
        t = typed + 0.45
        for raw in output:
            for row in wrap(cells(raw)):
                lines.append((row, t, None))
            t += pause_after(raw)
        t += 1.3
    total = t + 2.6
    rows = min(len(lines), MAX_ROWS)
    width = round(PAD * 2 + COLS * CHAR_W)
    height = TITLE_H + PAD * 2 + rows * LINE_H
    frac = lambda s: f"{min(max(s / total, 0.0001), 0.99):.5f}"
    loop = f'dur="{total:.2f}s" repeatCount="indefinite"'

    body, defs, scroll = [], [], [(0.0, 0)]
    for i, (row, at, typed) in enumerate(lines):
        y = TITLE_H + PAD + i * LINE_H + 14
        if i >= rows:
            scroll.append((at, (i + 1 - rows) * LINE_H))
        show = f'<animate attributeName="opacity" calcMode="discrete" values="0;1;0" keyTimes="0;{frac(at)};0.995" {loop}/>'
        text = f'<text x="{PAD}" y="{y}" xml:space="preserve">'
        if typed is None:
            body.append(f"<g>{show}{text}{tspans(row)}</text></g>")
            continue
        # A command: the prompt appears, then the text is typed out under a cursor.
        x0 = PAD + 2 * CHAR_W
        w = (len(row) - 2) * CHAR_W
        grow = f'values="0;0;{w:.1f};{w:.1f}" keyTimes="0;{frac(at + 0.25)};{frac(typed)};1" {loop}'
        defs.append(
            f'<clipPath id="k{i}"><rect x="{x0:.1f}" y="{y - 14}" width="{w:.1f}" height="{LINE_H}">'
            f'<animate attributeName="width" {grow}/></rect></clipPath>'
        )
        cursor = (
            f'<rect x="{x0:.1f}" y="{y - 12}" width="{CHAR_W:.1f}" height="15" fill="{FG}" opacity="0">'
            f'<animate attributeName="x" values="{x0:.1f};{x0:.1f};{x0 + w:.1f};{x0 + w:.1f}" '
            f'keyTimes="0;{frac(at + 0.25)};{frac(typed)};1" {loop}/>'
            f'<animate attributeName="opacity" calcMode="discrete" values="0;0.8;0" '
            f'keyTimes="0;{frac(at)};{frac(typed + 0.3)}" {loop}/></rect>'
        )
        body.append(
            f"<g>{show}{text}{tspans(row[:2])}</text>"
            f'<g clip-path="url(#k{i})">{text}{tspans([(" ", (None, False, False))] * 2 + row[2:])}</text></g>{cursor}</g>'
        )

    scroller = ""
    if len(scroll) > 1:
        scroller = (
            f'<animateTransform attributeName="transform" type="translate" calcMode="discrete" '
            f'values="{";".join(f"0 {-off}" for _, off in scroll)}" '
            f'keyTimes="{";".join(frac(at) if at else "0" for at, _ in scroll)}" {loop}/>'
        )
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" font-family="{FONT}" font-size="{SIZE}" fill="{FG}" role="img" aria-label="{html.escape(title)}">
<title>{html.escape(title)}</title>
<defs><clipPath id="screen"><rect x="0" y="{TITLE_H}" width="{width}" height="{height - TITLE_H}"/></clipPath>{"".join(defs)}</defs>
<rect width="{width}" height="{height}" rx="10" fill="{BG}"/>
<path d="M0 10a10 10 0 0 1 10-10h{width - 20}a10 10 0 0 1 10 10v{TITLE_H - 10}h-{width}z" fill="{BAR}"/>
<circle cx="20" cy="17" r="6" fill="#ff5f57"/><circle cx="40" cy="17" r="6" fill="#febc2e"/><circle cx="60" cy="17" r="6" fill="#28c840"/>
<text x="{width / 2}" y="22" text-anchor="middle" fill-opacity="0.55">{html.escape(title)}</text>
<g clip-path="url(#screen)"><g>{scroller}
{chr(10).join(body)}
</g></g>
</svg>
"""


def cut(lines, before):
    """Keep output up to the first line containing `before`."""
    for i, line in enumerate(lines):
        if before in SGR.sub("", line):
            return lines[:i]
    return lines


# --------------------------------------------------------------------- script

def main():
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        stage = Stage(pathlib.Path(tmp).resolve())
        recordings = {}

        recordings["overview"] = ("clank", [("clank", stage.run("clank"))])

        # A donor's first minutes.
        init = stage.run("clank init")
        config = stage.home / ".clankathome" / "config.toml"
        config.write_text(
            config.read_text()
            .replace("repos = []", 'repos = ["demo/greeter"]')
            .replace("max_units_per_day = 3", "max_units_per_day = 5")
        )
        recordings["setup"] = ("getting started", [
            ("clank init", init),
            ("clank doctor", stage.run("clank doctor")),
        ])

        # The whole loop, simulated locally.
        recordings["demo"] = ("clank demo", [
            ("clank demo", cut(stage.run("clank demo"), "comment on #8")),
        ])

        # Leave a simulated day's work unposted in ada's home, then look at it.
        stage.run(f"clank demo --into {stage.home / '.clankathome'}")
        time.sleep(1)
        recordings["status"] = ("clank status", [("clank status", stage.run("clank status"))])
        fix = next(p.stem for p in (stage.home / ".clankathome" / "outbox").glob("*-fix-*.json"))
        recordings["outbox"] = ("reviewing before anything is posted", [
            ("clank outbox", stage.run("clank outbox")),
            (f"clank outbox show {fix}", stage.run(f"clank outbox show {fix}")),
        ])
        recordings["pause"] = ("stepping away", [
            ("clank pause 2h", stage.run("clank pause 2h")),
            ("clank resume", stage.run("clank resume")),
        ])

        # A maintainer opting a project in.
        (stage.project / ".github").mkdir()
        stage.run("clank manifest init > .github/clank.toml", cwd=stage.project)
        recordings["manifest"] = ("opting a project in", [
            ("clank manifest init > .github/clank.toml", []),
            ("clank manifest check", stage.run("clank manifest check", cwd=stage.project)),
        ])

        for name, (title, steps) in recordings.items():
            path = OUT / f"{name}.svg"
            path.write_text(render(title, steps))
            lines = sum(len(o) for _, o in steps)
            print(f"wrote {path.relative_to(ROOT)}  ({lines} lines of output)")


if __name__ == "__main__":
    main()
