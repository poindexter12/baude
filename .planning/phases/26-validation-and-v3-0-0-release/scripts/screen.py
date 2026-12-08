"""Replay a raw pty capture through a minimal screen model and print the
screen at each requested byte offset. Enough for ratatui's crossterm backend,
which writes only the cells that changed: cursor moves, erases, printable
UTF-8 and tabs are applied; SGR, OSC, mode switches and the alternate screen
are ignored. Grepping the raw bytes finds split, partial strings, so every
check on what the TUI drew goes through this model.

usage: python3 -I screen.py <raw-file> <rows> <cols> [<offset>...]
With no offset the screen after the last byte is printed.

Importable: `replay(raw, rows, cols)` returns the screen after `raw` as a list
of right-stripped lines, `replay_at(raw, rows, cols, offsets)` the screen at
each offset, and `Screen` consumes a stream chunk by chunk, keeping a split
escape sequence or UTF-8 character for the next chunk.
"""
import codecs
import re
import sys

CSI = re.compile(rb"\x1b\[([0-9;:?<>=]*)([ -/]*)([@-~])")
CSI_PREFIX = re.compile(rb"\x1b\[[0-9;:?<>=]*[ -/]*")


class Screen:
    def __init__(self, rows, cols):
        self.rows, self.cols = rows, cols
        self.grid = [[" "] * cols for _ in range(rows)]
        self.r = self.c = 0
        self.saved = (0, 0)
        self.pending = b""
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")

    def _text(self, chunk):
        for ch in self.decoder.decode(chunk):
            if ch == "\r":
                self.c = 0
            elif ch == "\n":
                self.r = min(self.r + 1, self.rows - 1)
            elif ch == "\b":
                self.c = max(self.c - 1, 0)
            elif ch == "\t":
                self.c = min((self.c // 8 + 1) * 8, self.cols - 1)
            elif ch >= " " and ch != "\x7f":
                if self.c >= self.cols:
                    continue
                self.grid[self.r][self.c] = ch
                self.c += 1

    def _csi(self, params, final):
        body = params.lstrip("?<>=")
        nums = []
        for part in body.split(";") if body else []:
            head = part.split(":")[0]
            nums.append(int(head) if head.isdigit() else 0)

        def n(index, default):
            value = nums[index] if len(nums) > index else 0
            return value if value else default

        rows, cols = self.rows, self.cols
        if final in ("H", "f"):
            self.r = min(max(n(0, 1) - 1, 0), rows - 1)
            self.c = min(max(n(1, 1) - 1, 0), cols - 1)
        elif final == "G" or final == "`":
            self.c = min(max(n(0, 1) - 1, 0), cols - 1)
        elif final == "d":
            self.r = min(max(n(0, 1) - 1, 0), rows - 1)
        elif final == "A":
            self.r = max(self.r - n(0, 1), 0)
        elif final == "B":
            self.r = min(self.r + n(0, 1), rows - 1)
        elif final == "C":
            self.c = min(self.c + n(0, 1), cols - 1)
        elif final == "D":
            self.c = max(self.c - n(0, 1), 0)
        elif final == "E":
            self.r, self.c = min(self.r + n(0, 1), rows - 1), 0
        elif final == "F":
            self.r, self.c = max(self.r - n(0, 1), 0), 0
        elif final == "K":
            mode = nums[0] if nums else 0
            row = self.grid[self.r]
            if mode == 0:
                row[self.c:] = [" "] * (cols - self.c)
            elif mode == 1:
                row[: self.c + 1] = [" "] * (self.c + 1)
            elif mode == 2:
                self.grid[self.r] = [" "] * cols
        elif final == "J":
            mode = nums[0] if nums else 0
            if mode == 0:
                self.grid[self.r][self.c:] = [" "] * (cols - self.c)
                for row in range(self.r + 1, rows):
                    self.grid[row] = [" "] * cols
            elif mode == 1:
                for row in range(0, self.r):
                    self.grid[row] = [" "] * cols
                self.grid[self.r][: self.c + 1] = [" "] * (self.c + 1)
            elif mode in (2, 3):
                self.grid = [[" "] * cols for _ in range(rows)]
        elif final == "s":
            self.saved = (self.r, self.c)
        elif final == "u":
            self.r, self.c = self.saved
        # SGR (m), modes (h, l), queries (c, n, u, t) and anything else: no cells.

    def feed(self, chunk):
        data = self.pending + bytes(chunk)
        self.pending = b""
        i, end = 0, len(data)
        while i < end:
            esc = data.find(b"\x1b", i)
            if esc < 0:
                self._text(data[i:])
                return self
            if esc > i:
                self._text(data[i:esc])
            i = esc
            if i + 1 >= end:
                self.pending = data[i:]
                return self
            kind = data[i + 1 : i + 2]
            if kind == b"[":
                m = CSI.match(data, i)
                if m:
                    self._csi(m.group(1).decode("ascii", "replace"), m.group(3).decode("ascii"))
                    i = m.end()
                    continue
                if CSI_PREFIX.fullmatch(data, i):
                    self.pending = data[i:]
                    return self
                i += 2
            elif kind in (b"]", b"P", b"_", b"^"):
                bel = data.find(b"\x07", i + 2)
                st = data.find(b"\x1b\\", i + 2)
                stops = [x for x in ((bel, 1), (st, 2)) if x[0] >= 0]
                if not stops:
                    self.pending = data[i:]
                    return self
                at, width = min(stops)
                i = at + width
            elif kind in (b"(", b")", b"*", b"+", b"#", b"%"):
                if i + 2 >= end:
                    self.pending = data[i:]
                    return self
                i += 3
            elif kind == b"7":
                self.saved = (self.r, self.c)
                i += 2
            elif kind == b"8":
                self.r, self.c = self.saved
                i += 2
            else:
                i += 2
        return self

    def lines(self):
        return ["".join(row).rstrip() for row in self.grid]


def replay(raw, rows, cols):
    """The screen after every byte of `raw`, as right-stripped lines."""
    return Screen(rows, cols).feed(raw).lines()


def replay_at(raw, rows, cols, offsets):
    """The screen at each byte offset of `raw`, keyed by offset."""
    return {off: replay(raw[:off], rows, cols) for off in sorted(set(offsets))}


def main():
    if len(sys.argv) < 4:
        sys.exit("usage: python3 -I screen.py <raw-file> <rows> <cols> [<offset>...]")
    raw, rows, cols = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
    with open(raw, "rb") as handle:
        data = handle.read()
    offsets = [int(x) for x in sys.argv[4:]] or [len(data)]
    for off, lines in replay_at(data, rows, cols, offsets).items():
        print(f"===== screen at byte {off}")
        for line in lines:
            if line:
                print(line)


if __name__ == "__main__":
    main()
