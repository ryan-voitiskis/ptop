"""Exercise a disconnected terminal with no controlling session to send SIGHUP."""

import fcntl
import os
import pty
import select
import struct
import subprocess
import sys
import termios
import time


def wait_for(fd, marker):
    output = bytearray()
    end = time.monotonic() + 10
    while marker not in output:
        if not select.select([fd], [], [], max(0, end - time.monotonic()))[0]:
            raise TimeoutError(f"ptop never displayed {marker!r}")
        data = os.read(fd, 8192)
        if not data:
            raise EOFError("ptop exited before the terminal was closed")
        output.extend(data)


def check_hangup(paused):
    master, slave = pty.openpty()
    with os.fdopen(master, "rb+", buffering=0) as terminal, os.fdopen(slave, "rb") as tty:
        fcntl.ioctl(tty, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
        with subprocess.Popen(
            [sys.argv[1], "--no-processes"], stdin=tty, stdout=tty, start_new_session=True
        ) as child:
            tty.close()
            try:
                wait_for(master, b"Dracula")
                if paused:
                    terminal.write(b" ")
                    wait_for(master, b"PAUSED")
                # Drain the frame so the disconnect reaches the input wait, not a write.
                while select.select([master], [], [], 0.15)[0]:
                    if not os.read(master, 8192):
                        raise EOFError("ptop stopped before the terminal was closed")
                terminal.close()
                if child.wait(timeout=3) != 0:
                    raise RuntimeError("unclean exit after terminal hangup")
            finally:
                if child.poll() is None:
                    child.kill()


check_hangup(paused=False)
check_hangup(paused=True)
