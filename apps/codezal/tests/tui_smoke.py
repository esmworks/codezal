"""Drives the terminal UI in a pseudo-terminal: a paste, chat, two reads put on one line and their finished turn
opened with a click, a permission question, a tool call, a command in the background seen and stopped with /jobs, the session picker,
stopping a turn with Esc and quitting with Ctrl-D. Usage: tui_smoke.py <scratch dir> <fake provider port> <codezal binary>.
Prints one "<needle>: yes|NO" line per expected text and the exit status."""
import os, pty, sys, time, select, re, subprocess, json, signal
sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import tuiterm
iso = sys.argv[1]; port = sys.argv[2]
exe = sys.argv[3]
os.makedirs(iso + "/home/.codezal", exist_ok=True); os.makedirs(iso + "/work", exist_ok=True)
for name in ("a", "b"):
    open(f"{iso}/work/{name}.txt", "w").write(f"file {name}\n")
json.dump({"model": "fake-model", "defaultMode": "ask", "provider": {"apiType": "openai", "baseUrl": f"http://127.0.0.1:{port}/v1", "apiKeyEnv": "FAKE_KEY"}}, open(iso + "/home/.codezal/config.json", "w"))
env = {"PATH": os.environ["PATH"], "CODEZAL_AUTO_TITLE": "0", "HOME": iso + "/home", "CODEZAL_HOME": iso + "/home/.codezal", "FAKE_KEY": "test-key", "TERM": "xterm-256color", "LANG": "C.UTF-8"}
pid, fd = pty.fork()
if pid == 0:
    os.chdir(iso + "/work")
    os.execve(exe, [exe], env)
import fcntl, termios, struct
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
out = b""
def pump(t):
    global out
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.1)
        if r:
            try: out += os.read(fd, 65536)
            except OSError: return
def send(s, wait=1.5):
    os.write(fd, s.encode()); pump(wait)
pump(2)
send("\x1b[200~a\nb\nc\x1b[201~", 1)  # a pasted text of several lines is shown as a label
send("\x03", 1)     # Ctrl-C clears the input
send("hello\r", 2)
send("read two files please\r", 3)
# A click on each row of the transcript in turn: the one with the folded turn opens it, and the reads' line under
# it then opens too, listing each read. The terminal reports clicks as SGR mouse events. Only the cells that change
# are sent, so a mark that stays in its cell, as ▸ does when the reads' line becomes the turn's, is not looked for.
for row in range(1, 30):
    send(f"\x1b[<0;5;{row}M\x1b[<0;5;{row}m", 0.1)
pump(0.5)
send("run the shell command please\r", 2)
send("y", 2)        # allow the permission question
send("run a background shell command please\r", 2)
send("y", 3)        # allow it; it starts in the background and the turn ends
send("/jobs\r", 1.5)  # lists it
send("\x04", 0.5)   # a first Ctrl+D asks
send("\x1b", 1)     # Esc leaves the list without stopping it
send("/jobs\r", 1.5)
send("\r", 2)       # opens its output
page = len(out)     # the stream up to here ends with its output on the screen
send("\x1b", 0.3)   # Esc twice stops it
send("\x1b", 2.5)
send("\x1b", 1)     # once it has ended, Esc goes back
send("/sessions\r", 1.5)  # opens the session picker
send("\x1b", 1)     # Esc with an empty search closes it; what follows goes to the chat again
send("slow answer please\r", 2)
send("\x1b", 2)     # Esc stops the turn
send("\x04", 2)     # Ctrl-D quits
_, status = os.waitpid(pid, 0)
text = re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b" ", out).decode("utf-8", "replace")
# Answers are drawn a few characters a frame, and the terminal is sent only the cells that changed, so a sentence
# arrives in pieces with cursor moves between them: compare without spaces.
text = re.sub(r"\s+", "", text)
for needle in ["[Pasted text #1 +2 lines]", "Hello from the fake model", "Explored 2 files", "2 steps · 2 reads",
               "▾ 2 steps", "Read a.txt · 1 line", "Run this command?", "echo codezal-fixture", "codezal-fixture", "Sessions · this folder", "stopped", "Done.",
               "Background commands", "1 background command", "bg-fixture-out", "stops this command", "was stopped"]:
    # Computed outside the f-string: a backslash inside one is an error before Python 3.12.
    found = re.sub(r"\s+", "", needle) in text
    # The output's cells may hold the same letters as what was drawn there before, which are then not sent again;
    # its line is looked for on the screen the stream draws.
    if needle == "bg-fixture-out":
        screen = tuiterm.Screen(40, 120)
        screen.feed(out[:page])
        found = needle in screen.text()
    print(f"{needle!r}: {'yes' if found else 'NO'}")
print("exit status", os.waitstatus_to_exitcode(status))
