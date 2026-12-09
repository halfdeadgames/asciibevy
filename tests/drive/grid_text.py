"""Read the running game's terminal grids as text (Python 3 standard library only).

Calls the game's `game/grid_text` remote method (crates/asciibevy_demo/src/drive_checks.rs) on the port the input
driver opens. The driver opens that port only when asked, so start the game with
`cargo dev -- --drive-port 15702` (a plain `cargo dev` leaves the driver idle with no port).
Grids are picked by their `Name` component, such as "Test card" or "Font box".

    python -I tests/drive/grid_text.py dump [--grid NAME]
    python -I tests/drive/grid_text.py row --grid NAME --row N
    python -I tests/drive/grid_text.py expect --grid NAME --row N [--column X] --text TEXT

`dump` shows control characters (such as glyph 0) as Unicode control pictures so the terminal
stays readable; `row` and `expect` use the raw glyphs. `expect` compares TEXT with the cells
starting at column X (default 0) of row N, so trailing cells of the row are not checked.

Inside a .jsonl drive script, use the `grid_text` driver check instead, so the run itself fails:
    {"command":"expect","check":"grid_text","arguments":{"grid":"Test card","row":0},"equals":"..."}

Exit codes: 0 ok (or match), 1 mismatch, 2 game not reachable, 3 remote error or grid not found.
"""

import argparse
import json
import sys
import urllib.error
import urllib.request

DEFAULT_PORT = 15702
TIMEOUT_SECONDS = 10


class GridError(Exception):
    """A problem reported with exit code 3."""


def query_grids(port):
    """Return a list of (name or None, width, height, row strings) for every grid."""
    body = {"jsonrpc": "2.0", "id": 1, "method": "game/grid_text"}
    request = urllib.request.Request(
        f"http://127.0.0.1:{port}",
        data=json.dumps(body).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(request, timeout=TIMEOUT_SECONDS) as response:
        reply = json.load(response)
    if "error" in reply:
        raise GridError(f"remote error: {reply['error'].get('message', reply['error'])}")
    grids = [(grid["name"], grid["width"], grid["height"], grid["rows"])
             for grid in reply["result"]]
    if not grids:
        raise GridError("the game has no terminal grids")
    return grids


def pick_grid(grids, name):
    """Find the grid with this name, or the only grid when no name is given."""
    if name is None:
        if len(grids) == 1:
            return grids[0]
        names = ", ".join(repr(grid[0]) for grid in grids)
        raise GridError(f"{len(grids)} grids found ({names}); pass --grid NAME")
    matches = [grid for grid in grids if grid[0] == name]
    if len(matches) != 1:
        names = ", ".join(repr(grid[0]) for grid in grids)
        raise GridError(f"{len(matches)} grids named {name!r}; grids are: {names}")
    return matches[0]


def row_text(grid, row):
    _name, _width, height, rows = grid
    if not 0 <= row < height:
        raise GridError(f"row {row} is outside the grid (height {height})")
    return rows[row]


def visible(text):
    """Swap control characters for their Unicode control pictures."""
    return "".join(chr(0x2400 + ord(c)) if ord(c) < 0x20 else c for c in text)


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--port", type=int, default=DEFAULT_PORT)
    commands = parser.add_subparsers(dest="action", required=True)
    dump = commands.add_parser("dump", help="print grids as numbered rows")
    dump.add_argument("--grid", help="only this grid (by Name)")
    row = commands.add_parser("row", help="print one row as raw text")
    expect = commands.add_parser("expect", help="check text in one row")
    for sub in (row, expect):
        sub.add_argument("--grid", help="grid Name (optional when only one grid exists)")
        sub.add_argument("--row", type=int, required=True)
    expect.add_argument("--column", type=int, default=0)
    expect.add_argument("--text", required=True)
    return parser


def run(args):
    grids = query_grids(args.port)
    if args.action == "dump":
        chosen = [pick_grid(grids, args.grid)] if args.grid else grids
        for grid in chosen:
            name, width, height, _glyphs = grid
            print(f"{name!r} {width}x{height}")
            for row in range(height):
                print(f"{row:3} |{visible(row_text(grid, row))}|")
        return 0
    grid = pick_grid(grids, args.grid)
    text = row_text(grid, args.row)
    if args.action == "row":
        print(text)
        return 0
    if args.column < 0 or args.column + len(args.text) > len(text):
        raise GridError(f"--column {args.column} with {len(args.text)} characters goes past "
                        f"the row (width {len(text)})")
    actual = text[args.column:args.column + len(args.text)]
    if actual == args.text:
        print("match")
        return 0
    print(f"mismatch at row {args.row}, column {args.column}")
    print(f"  expected |{visible(args.text)}|")
    print(f"  actual   |{visible(actual)}|")
    return 1


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    args = build_parser().parse_args()
    try:
        return run(args)
    except GridError as error:
        print(error, file=sys.stderr)
        return 3
    except (urllib.error.URLError, ConnectionError, TimeoutError) as error:
        print(
            f"game not reachable on port {args.port}: {error}\n"
            f"Start the game with: cargo dev -- --drive-port {args.port}",
            file=sys.stderr,
        )
        return 2


if __name__ == "__main__":
    sys.exit(main())
