#!/usr/bin/env python3
"""Checks the assistant on a running panel, with a made-up AI service in place of
a real one.

    python3 tests/assistant/assistant.py http://127.0.0.1:8100 USER PASSWORD SERVER

USER is an admin, SERVER the id of a server that may be changed. The panel has to
reach this machine on 127.0.0.1. Only for test panels: it changes the assistant's
settings and writes files on the server.
"""
import http.cookiejar
import http.server
import json
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

BASE, USER, PASSWORD, SERVER = sys.argv[1:5]
SEEN = []  # what the fake service was sent
SCRIPT = []  # what it answers next: text, or (tool, arguments) pairs


class FakeAI(http.server.BaseHTTPRequestHandler):
    """All three formats, by path. The first message of a chat decides nothing:
    answers come from SCRIPT."""

    def do_GET(self):
        if self.headers.get("authorization") == "Bearer bad" or self.headers.get("x-api-key") == "bad":
            return self.reply(401, {"error": {"message": "invalid key"}})
        self.reply(200, {"data": [{"id": "claude-opus-5-6", "display_name": "Opus"}, {"id": "gpt-6-test"}, {"id": "small"}]})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        SEEN.append((self.path, body))
        step = SCRIPT.pop(0) if SCRIPT else "Done."
        if isinstance(step, int):
            return self.reply(step, {"error": {"message": f"made-up {step}"}})
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        kind = self.path.rsplit("/", 1)[-1]
        for e in {"messages": self.anthropic, "responses": self.openai, "completions": self.chat}[kind](step):
            self.wfile.write(f"data: {json.dumps(e)}\n\n".encode())
            self.wfile.flush()
            if isinstance(step, str) and "slow" in step:
                time.sleep(0.3)

    def words(self, step):
        return [w + " " for w in step.split(" ")] if isinstance(step, str) else []

    def chat(self, step):
        for w in self.words(step):
            yield {"choices": [{"delta": {"content": w}}]}
        if not isinstance(step, str):
            for i, (name, args) in enumerate(step):
                yield {"choices": [{"delta": {"tool_calls": [{"index": i, "id": f"call{len(SEEN)}_{i}", "function": {"name": name, "arguments": json.dumps(args)}}]}}]}
        yield {"choices": [{"delta": {}, "finish_reason": "stop" if isinstance(step, str) else "tool_calls"}]}

    def anthropic(self, step):
        yield {"type": "message_start", "message": {}}
        yield {"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}
        yield {"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "Let me see."}}
        yield {"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "SIGNED"}}
        yield {"type": "content_block_stop", "index": 0}
        if isinstance(step, str):
            yield {"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}
            for w in self.words(step):
                yield {"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": w}}
        else:
            for i, (name, args) in enumerate(step):
                yield {"type": "content_block_start", "index": i + 1, "content_block": {"type": "tool_use", "id": f"toolu{len(SEEN)}_{i}", "name": name, "input": {}}}
                yield {"type": "content_block_delta", "index": i + 1, "delta": {"type": "input_json_delta", "partial_json": json.dumps(args)}}
        yield {"type": "message_delta", "delta": {"stop_reason": "end_turn"}}
        yield {"type": "message_stop"}

    def openai(self, step):
        yield {"type": "response.output_item.done", "item": {"type": "reasoning", "id": "rs1", "encrypted_content": "SEALED", "summary": []}}
        for w in self.words(step):
            yield {"type": "response.output_text.delta", "delta": w}
        if not isinstance(step, str):
            for i, (name, args) in enumerate(step):
                yield {"type": "response.output_item.done", "item": {"type": "function_call", "id": f"fc{i}", "call_id": f"call{len(SEEN)}_{i}", "name": name, "arguments": json.dumps(args)}}
        yield {"type": "response.completed", "response": {}}

    def reply(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *a):
        pass


ai = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeAI)
threading.Thread(target=ai.serve_forever, daemon=True).start()
AI = f"http://127.0.0.1:{ai.server_port}/v1"


class Panel:
    def __init__(self, key=None):
        self.key, self.jar = key, http.cookiejar.CookieJar()
        self.o = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.jar))

    def raw(self, method, path, body=None):
        xsrf = next((c.value for c in self.jar if c.name == "XSRF-TOKEN"), "")
        h = {"Accept": "application/json", "Content-Type": "application/json", "X-XSRF-TOKEN": urllib.parse.unquote(xsrf)}
        if self.key:
            h["Authorization"] = f"Bearer {self.key}"
        return self.o.open(urllib.request.Request(BASE + path, method=method, headers=h, data=None if body is None else json.dumps(body).encode()), timeout=90)

    def call(self, method, path, body=None):
        try:
            with self.raw(method, path, body) as r:
                t = r.read()
                return r.status, json.loads(t) if t else None
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b"null")

    def login(self, user, password):
        self.call("GET", "/sanctum/csrf-cookie")
        code, body = self.call("POST", "/auth/login", {"user": user, "password": password})
        assert code == 200, body
        return self


def check(what, ok, detail=""):
    print(f"  {'ok  ' if ok else 'FAIL'} {what}{'' if ok else f'  {detail}'}", flush=True)
    if not ok:
        sys.exit(1)


C, A = "/api/client/assistant", "/api/application"
admin = Panel().login(USER, PASSWORD)


def settings(**s):
    code, body = admin.call("PATCH", f"{A}/assistant", s)
    check(f"settings {s}", code == 200, body)


def follow(p, chat):
    """Reads the events until the run ends; the chat as it is then, and the text that arrived."""
    text = ""
    with p.raw("GET", f"{C}/chats/{chat}/events") as r:
        check("the events aren't compressed", r.headers.get("content-encoding") is None)
        for line in r:
            if line.startswith(b"data: "):
                e = json.loads(line[6:])
                if e["t"] == "text":
                    text += e["d"]
                if e["t"] == "end":
                    return e["chat"], text


def ask(p, text, script, level="full", chat=None, conn=None, model="small", server=SERVER):
    SCRIPT[:] = script
    SEEN.clear()
    m = {"text": text, "connection": conn or CONN, "model": model, "level": level, "server": server}
    code, body = p.call("POST", f"{C}/chats/{chat}/messages" if chat else f"{C}/chats", m)
    if code != 200:
        return code, body
    return code, follow(p, body["id"])[0]


def tools(chat):
    return [t for turn in chat["turns"] for t in turn.get("tools", [])]


print("Off by default")
admin.call("PATCH", f"{A}/extensions/assistant", {"enabled": False})
check("nobody can use it", admin.call("GET", C)[0] == 403)
check("the page doesn't show it", "assistant" not in admin.call("GET", "/api/ribbon/config")[1])
code, body = admin.call("PATCH", f"{A}/extensions/assistant", {"enabled": True})
check("the switch turns it on", any(e["id"] == "assistant" and e["enabled"] for e in body["data"]), body)
settings(everyone=False, own=True, chatgpt_everyone=False, mcp=False, level_users="edit", level_admins="full", daily=0,
         groups=["console", "power", "files", "backups", "schedules", "databases", "network", "startup", "users", "settings", "extensions"])

print("Accounts")
code, body = admin.call("POST", f"{C}/connections/check", {"provider": "custom", "url": AI, "key": "bad"})
check("a wrong key is refused", code == 400 and "refused the API key" in body["errors"][0]["detail"], body)
code, body = admin.call("POST", f"{C}/connections/check", {"provider": "custom", "url": AI, "key": "k"})
check("a good one lists models", code == 200 and len(body["models"]) == 3, body)
conns = {}
for provider in ("custom", "anthropic", "openai"):
    code, body = admin.call("POST", f"{C}/connections", {"provider": provider, "url": AI, "key": "topsecret", "shared": provider == "custom",
                                                        "models": [{"id": m, "name": m} for m in ("small", "claude-opus-5-6", "gpt-6-test")]})
    check(f"{provider} connected", code == 200, body)
    conns[provider] = body["id"]
CONN = conns["custom"]
code, body = admin.call("GET", C)
check("the key never comes back", "topsecret" not in json.dumps(body))

print("Doing things")
code, c = ask(admin, "write it", [[("write_file", {"path": "/ai/test.txt", "content": "one\ntwo\n"})], [("edit_file", {"path": "ai/test.txt", "old_text": "two", "new_text": "2"})],
                                  [("read_file", {"path": "/ai/test.txt"}), ("list_files", {"directory": "/ai"}), ("search_files", {"query": "ONE"})], "It is written."])
t = tools(c)
check("files are written, changed, read, listed and found", [x["status"] for x in t] == ["done"] * 5 and t[2]["output"] == "one\n2\n" and "test.txt" in t[3]["output"] and "/ai/test.txt:1: one" in t[4]["output"], t)
check("the answer is there", c["turns"][-1]["text"].strip() == "It is written." and not c["running"], c)
check("the model was told where the person is", f"id {SERVER}" in SEEN[0][1]["messages"][1]["content"], SEEN[0])
check("it got the results", SEEN[-1][1]["messages"][-1]["role"] == "tool")
code, act = admin.call("GET", f"/api/client/servers/{SERVER}/activity?per_page=20")
check("the activity log has it", "server:file.write" in json.dumps(act))
code, c = ask(admin, "look", [[("server_status", {}), ("read_console", {}), ("list_servers", {}), ("panel_api", {"method": "GET", "path": f"/api/client/servers/{SERVER}/backups"})]])
check("status, console, servers and the API", [x["status"] for x in tools(c)] == ["done"] * 4, tools(c))
code, c = ask(admin, "bad", [[("nonsense", {}), ("read_file", {"path": "/nope"}), ("panel_api", {"method": "GET", "path": "/api/client/account"}), ("panel_api", {"method": "GET", "path": "/api/application/nodes"})]])
check("mistakes and what's off limits fail", [x["status"] for x in tools(c)] == ["failed", "failed", "failed", "denied"], tools(c))

print("Asking first")
code, c = ask(admin, "delete", [[("delete_files", {"paths": ["/ai/test.txt"]}), ("read_file", {"path": "/ai/test.txt"})]], level="ask")
chat, t = c["id"], tools(c)
check("a change waits, a look doesn't", [x["status"] for x in t] == ["asking", "done"], t)
SCRIPT[:] = ["Fine, I left it."]
code, c = admin.call("POST", f"{C}/chats/{chat}/decide", {"tool": t[0]["id"], "allow": False})
c, _ = follow(admin, chat)
check("no means no", tools(c)[0]["status"] == "denied" and "left it" in c["turns"][-1]["text"], c)
check("an answer counts once", admin.call("POST", f"{C}/chats/{chat}/decide", {"tool": t[0]["id"], "allow": True})[0] == 409)
code, c = ask(admin, "again", [[("delete_files", {"paths": ["/ai/test.txt"]})]], level="edit", chat=chat)
check("deleting asks at the edit level too", tools(c)[-1]["status"] == "asking", tools(c))
SCRIPT[:] = ["Gone."]
admin.call("POST", f"{C}/chats/{chat}/decide", {"tool": tools(c)[-1]["id"], "allow": True})
c, _ = follow(admin, chat)
check("yes does it", tools(c)[-1]["status"] == "done", tools(c))
code, c = ask(admin, "write", [[("write_file", {"path": "/ai/x.txt", "content": "x"})]], level="look")
check("look only changes nothing", tools(c)[0]["status"] == "denied", tools(c))
code, c = ask(admin, "write", [[("write_file", {"path": "/ai/x.txt", "content": "x"})]], level="ask")
chat = c["id"]
code, c = ask(admin, "never mind", ["OK."], level="ask", chat=chat)
check("writing something else is a no", tools(c)[0]["status"] == "denied", tools(c))

print("Other formats")
code, c = ask(admin, "hi", [[("server_status", {})], "Fine."], conn=conns["anthropic"], model="claude-opus-5-6")
path, sent = SEEN[-1]
check("Claude's reasoning goes back as it came", path.endswith("/messages") and sent["messages"][1]["content"][0] == {"type": "thinking", "thinking": "Let me see.", "signature": "SIGNED"}, sent["messages"])
check("with adaptive thinking and caching", sent["thinking"]["type"] == "adaptive" and "cache_control" in sent)
check("what it thought is shown", "Let me see." in c["turns"][1]["thought"])
first = SEEN[0][1]
chat = c["id"]
code, c = ask(admin, "more", ["Yes."], conn=conns["anthropic"], model="claude-opus-5-6", chat=chat)
again = SEEN[0][1]
check("the start of a chat never changes", again["system"] == first["system"] and again["tools"] == first["tools"] and again["messages"][: len(sent["messages"])] == sent["messages"])
code, c = ask(admin, "more", [400, "Still here."], conn=conns["anthropic"], model="claude-opus-5-6", chat=chat)
check("refused reasoning is left out", "SIGNED" not in json.dumps(SEEN[-1][1]) and "Still here" in c["turns"][-1]["text"], c["turns"][-1])
code, c = ask(admin, "and you", ["Hello."], conn=conns["openai"], model="gpt-6-test", chat=chat)
check("another service can take over", SEEN[-1][0].endswith("/responses") and "Hello" in c["turns"][-1]["text"], c["turns"][-1])
code, c = ask(admin, "tool", [[("server_status", {})], "Done."], conn=conns["openai"], model="gpt-6-test", chat=chat)
check("OpenAI's reasoning goes back", "SEALED" in json.dumps(SEEN[-1][1]["input"]))

print("When things go wrong")
code, c = ask(admin, "hi", [503, "Back."])
check("a hiccup is tried again", "Back" in c["turns"][-1]["text"], c)
code, c = ask(admin, "hi", [401])
check("a dead key is explained", "refused the API key" in (c["turns"][-1]["error"] or ""), c)
SCRIPT[:] = ["slow " * 60]
code, c = admin.call("POST", f"{C}/chats", {"text": "long", "connection": CONN, "model": "small", "level": "full", "server": None})
check("one run at a time in a chat", admin.call("POST", f"{C}/chats/{c['id']}/messages", {"text": "x", "connection": CONN, "model": "small", "level": "full"})[0] == 409)
time.sleep(1)
admin.call("POST", f"{C}/chats/{c['id']}/stop")
c, _ = follow(admin, c["id"])
check("stop keeps what was said", 0 < c["turns"][-1]["text"].count("slow") < 60 and not c["turns"][-1]["error"], c["turns"][-1])

print("Someone else")
name = f"ai{int(time.time())}"
code, u = admin.call("POST", f"{A}/users", {"username": name, "email": f"{name}@example.com", "first_name": "A", "last_name": "I", "password": "assistant-test-pw"})
check("a user", code == 201, u)
other = Panel().login(name, "assistant-test-pw")
check("not without everyone", other.call("GET", C)[0] == 403)
settings(everyone=True)
code, o = other.call("GET", C)
check("sees only the shared account and their levels", [x["id"] for x in o["connections"]] == [CONN] and o["levels"] == ["look", "ask", "edit"], o)
check("can't read others' chats", other.call("GET", f"{C}/chats/{chat}")[0] == 404 and other.call("GET", f"{C}/chats/{chat}/events")[0] == 404)
check("can't point the panel somewhere", other.call("POST", f"{C}/connections/check", {"provider": "custom", "url": AI, "key": "k"})[0] == 403
      and other.call("POST", f"{C}/connections/check", {"provider": "anthropic", "url": AI, "key": "k"})[0] == 403)
check("can't share or remove", other.call("DELETE", f"{C}/connections/{CONN}")[0] == 404)
check("can't take a level above theirs", ask(other, "x", [], level="full")[0] == 403)
check("can't change the settings", other.call("PATCH", f"{A}/assistant", {"everyone": True})[0] == 403)
check("can't use ChatGPT unless allowed", other.call("POST", f"{C}/chatgpt/begin")[0] == 403)
code, c = ask(other, "look", [[("server_status", {}), ("read_file", {"path": "/server.properties"}), ("panel_api", {"method": "GET", "path": "/api/application/users"})]], level="edit")
check("reaches nothing that isn't theirs", all(x["status"] in ("failed", "denied") for x in tools(c)), tools(c))
check("nor learns the server's name", "looking at the server" not in json.dumps(SEEN[0][1]["messages"]))
settings(daily=1)
ask(other, "x", ["1"], level="look")
check("the daily limit holds", ask(other, "x", ["2"], level="look")[0] == 429)
settings(groups=["console"], daily=0)
code, c = ask(admin, "x", [[("read_file", {"path": "/a"}), ("read_console", {})]])
check("what's turned off stays off", [x["status"] for x in tools(c)] == ["denied", "done"], tools(c))
admin.call("DELETE", f"{A}/users/{u['attributes']['id']}")

print("ChatGPT")
code, body = admin.call("POST", f"{C}/chatgpt/begin")
q = urllib.parse.parse_qs(urllib.parse.urlparse(body["url"]).query)
check("the sign-in asks for what it should", q["client_id"] == ["dynamic_agent_client"] and q["code_challenge_method"] == ["S256"] and q["redirect_uri"] == ["http://127.0.0.1:1455/auth/callback"]
      and q["ext_agent_host_id"][0].startswith("urn:uuid:") and "chatgpt.tokens.use.direct" in q["scope"][0], q)
check("nonsense is refused", admin.call("POST", f"{C}/chatgpt/finish", {"address": "http://127.0.0.1:1455/auth/callback?code=x&state=y"})[0] == 400)

print("Other AI apps")
settings(groups=["console", "files"])
code, k = admin.call("POST", "/api/client/account/api-keys", {"description": "assistant test", "allowed_ips": []})
key = k["attributes"]["identifier"] + k["meta"]["secret_token"]
app = Panel(key)
rpc = lambda p, m, params=None: p.call("POST", "/mcp", {"jsonrpc": "2.0", "id": 1, "method": m, "params": params or {}})
check("off until turned on", rpc(app, "tools/list")[0] == 403)
settings(mcp=True)
check("not with a browser's cookies", rpc(admin, "tools/list")[0] == 401)
code, r = rpc(app, "initialize", {"protocolVersion": "2025-06-18"})
check("says hello", r["result"]["protocolVersion"] == "2025-06-18" and "tools" in r["result"]["capabilities"], r)
check("takes notifications", app.call("POST", "/mcp", {"jsonrpc": "2.0", "method": "notifications/initialized"})[0] == 202)
code, r = rpc(app, "tools/list")
check("lists the tools", len(r["result"]["tools"]) == 12, r)
code, r = rpc(app, "tools/call", {"name": "write_file", "arguments": {"server": SERVER, "path": "/ai/mcp.txt", "content": "hi"}})
check("and runs them", r["result"]["isError"] is False, r)
code, r = rpc(app, "tools/call", {"name": "panel_api", "arguments": {"method": "GET", "path": "/api/application/users"}})
check("within the same limits", r["result"]["isError"] is True, r)
settings(level_admins="look")
code, r = rpc(app, "tools/call", {"name": "write_file", "arguments": {"server": SERVER, "path": "/ai/mcp.txt", "content": "hi"}})
check("look only here too", r["result"]["isError"] is True, r)
settings(level_admins="full", mcp=False)
admin.call("DELETE", f"/api/client/account/api-keys/{k['attributes']['identifier']}")

print("Cleaning up")
check("a chat can be deleted", admin.call("DELETE", f"{C}/chats/{chat}")[0] == 204 and admin.call("GET", f"{C}/chats/{chat}")[0] == 404)
for i in conns.values():
    admin.call("DELETE", f"{C}/connections/{i}")
check("accounts are gone", admin.call("GET", C)[1]["connections"] == [])
print("\nThe assistant works")
