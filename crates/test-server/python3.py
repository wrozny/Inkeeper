"""Lets the Python of Windows act as the python3 of a server: python3.py -I -X utf8 -c <code> [argument ...]

Lines end as on Linux, and it cannot go back in what it has written to a pipe. Windows only pretends
that this works, which breaks an archive.
"""

import io
import sys


class Pipe(io.BufferedWriter):
    def seekable(self):
        return False

    def tell(self):
        raise OSError("a pipe")


assert sys.argv[1:5] == ["-I", "-X", "utf8", "-c"], sys.argv
sys.stdout = io.TextIOWrapper(Pipe(sys.stdout.detach().detach()), encoding="utf-8", newline="\n")
code = sys.argv[5]
sys.argv = ["-c", *sys.argv[6:]]
exec(compile(code, "<string>", "exec"), {"__name__": "__main__"})
