"""The model's questions in the terminal UI, in a pseudo-terminal.

Usage: tui_question.py <codezal executable> <scratch folder>. Prints a line per check and exits non-zero on the
first that fails.

The model asks two questions with the `question` tool. The first shows its header, its numbered choices with what
each means and a row to answer in one's own words; pressing 2 takes the second choice and moves on. The second is
answered by typing. The answers reach the model as the call's result and show on the call in the transcript. A
question waiting while Ctrl+C is pressed closes and the turn stops.
"""

import json
import os
import sys

sys.dont_write_bytecode = True  # no __pycache__ in the source tree
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from tuiterm import Provider, Tui, check, last_user_text, setup  # noqa: E402

EXE, SCRATCH = sys.argv[1], sys.argv[2]
QUESTIONS = {"questions": [
    {"question": "Which database should it use?", "header": "Database",
     "options": [{"label": "Postgres", "description": "runs as a server"},
                 {"label": "SQLite", "description": "one file, nothing to run"}]},
    {"question": "What should the table be called?", "options": [{"label": "items"}, {"label": "things"}]},
]}
RESULTS = []


def answer(body):
    last = body["messages"][-1]
    if last["role"] == "tool":
        RESULTS.append(last["content"])
        return "Noted the answers."
    call = {"index": 0, "id": f"c{len(RESULTS)}", "type": "function",
            "function": {"name": "question", "arguments": json.dumps(QUESTIONS)}}
    return {"deltas": [{"tool_calls": [call]}], "finish": "tool_calls"}


provider = Provider(answer)
_, project, env = setup(SCRATCH, provider)
tui = Tui([EXE], env, project, rows=30, cols=100)
s = tui.screen
try:
    tui.wait_text("Enter send")
    tui.type("set up storage\r")
    tui.wait_text("Which database should it use?")
    check(s.find("Database · 1 of 2") is not None, "the header and the count are in the title", s)
    check(s.find("1. Postgres  runs as a server") is not None, "choices are numbered with what they mean", s)
    check(s.find("3. Type your own answer…") is not None, "the last row is for one's own answer", s)

    tui.send("2")
    tui.wait_text("What should the table be called?")
    check(s.find("Database · 1 of 2") is None, "the first question is gone", s)
    tui.type("stock_items")
    check(s.find("3. stock_items") is not None, "typing turns the last row into a field that shows the text", s)
    tui.send("\r")
    tui.wait_text("Noted the answers.")
    check(RESULTS == ['"Which database should it use?" → SQLite\n'
                      '"What should the table be called?" → "stock_items" (in their own words)'],
          f"the answers reach the model: {RESULTS}", s)
    check(s.find("→ SQLite") is not None, "the answers show on the call in the transcript", s)

    tui.type("again\r")
    tui.wait_text("Which database should it use?")
    tui.send("\x03")
    tui.wait_text("stopped")
    check(s.find("Type your own answer…") is None, "Ctrl+C closes the question and stops the turn", s)
    check(len(RESULTS) == 1, f"nothing was answered for it: {RESULTS}", s)

    tui.send("\x04")
    check(tui.exit() == 0, "codezal exits cleanly")
finally:
    tui.kill()
print("exit status 0")
