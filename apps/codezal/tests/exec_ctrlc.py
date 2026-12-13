"""Runs `codezal exec` in a pseudo-terminal, presses Ctrl-C mid-answer and prints the exit status."""
import os, pty, sys, time, select, json
iso, port, exe = sys.argv[1], sys.argv[2], sys.argv[3]  # scratch dir, fake provider port, codezal binary
os.makedirs(iso + "/h", exist_ok=True); os.makedirs(iso + "/w", exist_ok=True)
json.dump({"model": "fake-model", "provider": {"apiType": "openai", "baseUrl": f"http://127.0.0.1:{port}/v1", "apiKeyEnv": "K"}}, open(iso + "/h/config.json", "w"))
env = {"PATH": os.environ["PATH"], "CODEZAL_AUTO_TITLE": "0", "HOME": iso, "CODEZAL_HOME": iso + "/h", "K": "test-key"}
pid, fd = pty.fork()
if pid == 0:
    os.chdir(iso + "/w"); os.execve(exe, [exe, "exec", "slow answer please"], env)
out = b""
def pump(t):
    global out
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.1)
        if r:
            try: out += os.read(fd, 65536)
            except OSError: return
pump(2); os.write(fd, b"\x03"); pump(4)
wpid, status = os.waitpid(pid, os.WNOHANG)
if wpid == 0:
    os.kill(pid, 9); os.waitpid(pid, 0); print("still running after Ctrl-C")
else:
    print("exit", os.waitstatus_to_exitcode(status))
print(out.decode(errors="replace")[-200:].replace("\r", ""))
