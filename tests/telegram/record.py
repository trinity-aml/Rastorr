#!/usr/bin/env python3
"""Records what the bot of the Go server sends to Telegram into golden.json, which tests/telegram.rs replays.

Usage, without network access so that nothing depends on it:

    unshare -rn sh -c 'ip link set lo up; tests/telegram/record.py path/to/go/TorrServer'

Every step is one update from a pretended Telegram. LAST in it is the number of the last message of
the bot. Messages of step N get the numbers N * 100 and up.
"""

import collections
import concurrent.futures
import email.parser
import email.policy
import hashlib
import http.server
import json
import pathlib
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "compat"))
from torrents import Show  # noqa: E402

HASH, MISSING = Show.HASH, "18b51b5fb4c93a24861820fefc1d6b274fa849b9"
# seconds: how long the first reaction to a step may take, as changed settings restart the engine, and
# how long nothing comes any more after the last one
REACTION = 12
QUIET = 0.5
SLOW_STEPS = {"send a file": 2, "range": 2, "apply preset": 5}
USERS = {5: {"id": 5, "first_name": "Ann", "last_name": "B<c", "username": "ann"}, 6: {"id": 6, "first_name": "Eve"}}
SETTINGS = {
    "CacheSize": 67108864, "ReaderReadAHead": 95, "PreloadCache": 50, "UseDisk": True, "TorrentsSavePath": "DIR/cache",
    "ConnectionsLimit": 25, "TorrentDisconnectTimeout": 30, "DisableUPNP": True, "DisableDHT": True, "RetrackersMode": 0,
    "StoreSettingsInJson": True, "ResponsiveMode": True, "EnableTorznabSearch": True, "FriendlyName": "TV & more",
    "TorznabUrls": [{"Host": "http://127.0.0.1:INDEXER_PORT/ok", "Key": "k", "Name": "Two"}],
}


def text(text, user=5, chat=None, **more):
    chat = {"id": chat, "type": "supergroup"} if chat else {"id": user, "type": "private"}
    return {"message": {"message_id": 7, "date": 1, "from": USERS[user], "chat": chat, "text": text, **more}}


def reply(answer, buttons=(), number=8, user=5):
    """An answer to a message of the bot with these buttons."""
    message = {"message_id": number, "date": 1, "chat": {"id": user, "type": "private"}, "text": "?"}
    if buttons:
        rows = [[{"text": "x", "callback_data": "\f" + data}] for data in buttons]
        message["reply_markup"] = {"inline_keyboard": rows}
    return text(answer, user, reply_to_message=message)


def press(data, user=5, number=8):
    message = {"message_id": number, "date": 1, "chat": {"id": user, "type": "private"}, "text": "?"}
    return {"callback_query": {"id": "q1", "from": USERS[user], "chat_instance": "1", "message": message, "data": "\f" + data}}


def inline(query, user=5):
    return {"inline_query": {"id": "i1", "from": USERS[user], "query": query, "offset": ""}}


FILE = {"document": {"file_id": "f1", "file_unique_id": "u", "file_name": "Show.torrent", "mime_type": "application/x-bittorrent"}}

ADMIN = [
    ("empty list", text("/list")),
    ("nothing to delete", text("/clear")),
    ("nothing to show", text("/stats")),
    ("no hashes", text("/hash")),
    ("nothing saved", text("/db")),
    ("nothing to export", text("/export")),
    ("no categories", text("/categories")),
    ("no states", text("/status")),
    ("nothing to offer", inline("")),
    ("help", text("/start")),
    ("help as text", text("help")),
    ("unknown user", text("/list", user=6)),
    ("unknown command", text("/what")),
    ("unknown text", text("hello")),
    ("command for another bot", text("/list@other_bot")),
    ("command for this bot", text("/echo@Test_Bot")),
    ("command in a topic", text("/echo", chat=-100, message_thread_id=3, is_topic_message=True)),
    ("command in a group", text("/echo", chat=-100, message_thread_id=3)),
    ("language", text("/lang")),
    ("wrong language", text("/lang de")),
    ("to english", text("/lang en")),
    ("language again", text("/lang")),
    ("add nothing", text("/add")),
    ("import nothing", text("/import")),
    ("import text", text("/import nothing here")),
    ("add a file", {"message": {**text("")["message"], **FILE}}),
    ("list", text("/list")),
    ("compact list", text("/list compact")),
    ("turn the list", press("flist|0|1")),
    ("files", press(f"files|{HASH}")),
    ("files of nothing", press(f"files|{MISSING}")),
    ("update files", press(f"fifresh|0|{HASH}")),
    ("state", text("/status 1")),
    ("stop state", press(f"fstatusstop|{HASH}", number="LAST")),
    ("states", text("/status")),
    ("state of nothing", press(f"fstatus|{MISSING}")),
    ("cache", text(f"/cache {HASH}")),
    ("cache of nothing", text(f"/cache {MISSING}")),
    ("snake without torrent", text("/snake")),
    ("server", text("/server")),
    ("statistics", text("/stats")),
    ("hashes", text("/hash")),
    ("hash", text("/hash 1")),
    ("wrong hash", text("/hash 2")),
    ("saved", text("/db")),
    ("export", text("/export")),
    ("categories", text("/categories")),
    ("link", text("/link 1")),
    ("link to a file", text(f"/play {HASH} 2")),
    ("link without torrent", text("/link")),
    ("link by answer", reply("/link", [f"fall|all|{HASH}"])),
    ("pressed link", press(f"flink|{HASH}")),
    ("pressed link to a file", press(f"flink|{HASH}|2")),
    ("playlist", text("/m3u 1 fromlast")),
    ("playlist of nothing", text(f"/m3u {MISSING}")),
    ("pressed playlist", press(f"fm3u|{HASH}")),
    ("all playlists", text("/m3uall")),
    ("speed", text("/speedtest 20")),
    ("wrong speed", text("/speedtest 200")),
    ("rename", text("/set 1 New <name>")),
    ("rename without name", text("/set 1")),
    ("rename nothing", text("/set 9 x")),
    ("viewed", text("/viewed 1")),
    ("set viewed", text("/viewed set 1 2")),
    ("viewed files", text("/viewed 1")),
    ("files with a viewed one", press(f"files|{HASH}")),
    ("forget viewed", text("/viewed rem 1 2")),
    ("forget all viewed", text("/viewed rem 1")),
    ("viewed without file", text("/viewed set 1")),
    ("viewed without torrent", text("/viewed set")),
    ("preload nothing", text("/preload 1")),
    ("preload a wrong file", text("/preload 1 x")),
    ("ffprobe without file", text("/ffp 1")),
    ("inline list", inline("list")),
    ("inline search", inline("ab")),
    ("search nothing", text("/search")),
    ("rutor is off", text("/rutor x")),
    ("search", text("/torznab ab")),
    ("add a wrong result", press("fadd|99")),
    ("more of nothing", press("fmore|99")),
    ("empty queue", text("/queue")),
    ("send a file", press(f"fall|all|{HASH}")),
    ("range", reply("2-3", [f"fall|all|{HASH}"])),
    ("wrong range", reply("x", [f"fall|all|{HASH}"])),
    ("range of another list", reply("1-2", [f"files|{HASH}"])),
    ("cancel nothing", press("cancel|77")),
    ("settings", text("/settings")),
    *((f"settings page {page}", press(f"fset|page|{page}")) for page in ("1", "1a", "1b", "1c", "2", "2a", "2b", "2c", "3", "4")),
    ("switch", press("fset|dlna|1b")),
    ("switch back", press("fset|dlna|1b")),
    ("switch what is inverted", press("fset|pex|1b")),
    ("choose", press("fset|cache|128|2a")),
    ("choose a rate", press("fset|down|1024|2c")),
    ("wrong setting", press("fset|what|1a")),
    ("export settings", press("fset|export")),
    ("ask for a name", press("fset|ask|friendlyname")),
    ("name", reply("My <TV>", number="LAST")),
    ("ask for a path", press("fset|ask|sslcert")),
    ("cancel the path", press("fset|input_cancel", number="LAST")),
    ("answer too late", reply("/x/y.pem", number="LAST")),
    ("ask for an indexer", press("fset|ask|torznab_add")),
    ("indexer", reply("idx.local/api|key|Name", number="LAST")),
    ("ask for a test", press("fset|ask|torznab_test")),
    ("test", reply("http://127.0.0.1:INDEXER_PORT/ok|k", number="LAST")),
    ("no indexers", press("fset|torznab_clear")),
    ("viewed in the database", press("fset|storage_view|bbolt")),
    ("ask for reset", press("fset|reset_confirm")),
    ("no reset", press("fset|reset_def|0")),
    ("preset without name", text("/preset")),
    ("preset", text("/preset streaming")),
    ("no preset", press("fpreset|0", number="LAST")),
    ("preset with values", text("/preset cache 64 conn 30 retr add")),
    ("apply preset", press("fpreset|1", number="LAST")),
    ("limits", press("fset|page|2")),
    ("reset", press("fset|reset_def|1")),
    ("drop", text("/drop 1")),
    ("pressed drop", press(f"fdrop|{HASH}")),
    ("wrong button", press("what|1")),
    ("number of the page", press("fnop")),
    ("remove nothing", text(f"/remove {MISSING}")),
    ("ask for deletion", text("/clear")),
    ("no deletion", press("fclear|0")),
    ("pressed deletion", press(f"delete|{HASH}")),
    ("empty again", text("/list")),
    ("ask for shutdown", text("/shutdown")),
    ("no shutdown", press("fshutdown|0")),
]
OPEN = [
    ("everybody", text("/echo", user=6)),
    ("no settings", text("/settings", user=6)),
    ("no preset", text("/preset low", user=6)),
    ("no shutdown", text("/shutdown", user=6)),
    ("no buttons", press("fset|page|1", user=6)),
    ("no shutdown by button", press("fshutdown|1", user=6)),
    ("black list", text("/echo")),
]
SCENARIOS = {
    "admin": {"config": {"WhiteIds": [5], "BlackIds": None}, "steps": ADMIN},
    "open": {"config": {"WhiteIds": [], "BlackIds": [5]}, "steps": OPEN},
}


def cleaned(value):
    """A request without what means nothing."""
    if isinstance(value, dict):
        value = {k: cleaned(v) for k, v in value.items() if k not in ("unique", "switch_inline_query_current_chat")}
        return {k: v for k, v in value.items() if v not in ("", "false", None, [], {})}
    return [cleaned(v) for v in value] if isinstance(value, list) else value


class Telegram(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        self.answer(Show.FILE if self.path == "/file/botT:K/documents/f1.torrent" else b"")

    def do_POST(self):
        server, method = self.server, self.path.rpartition("/")[2]
        body = self.rfile.read(int(self.headers["Content-Length"])) if "Content-Length" in self.headers else self.read_chunks()
        if self.headers["Content-Type"].startswith("multipart/"):
            parameters = self.parts(body)
        else:
            parameters = json.loads(body or b"{}") or {}
        for name in ("reply_markup", "results", "commands"):
            if isinstance(parameters.get(name), str):
                parameters[name] = json.loads(parameters[name])
        result = True
        if method == "getUpdates":
            with server.news:
                server.news.wait_for(lambda: server.updates, 5)
                result, server.updates = server.updates, []
            return self.answer(json.dumps({"ok": True, "result": result}).encode())
        with server.news:
            if method == "getMe":
                result = {"id": 1, "is_bot": True, "first_name": "Bot", "username": "test_bot"}
            elif method == "getFile":
                result = {"file_id": "f1", "file_path": "documents/f1.torrent"}
            elif method in ("sendMessage", "sendDocument"):
                chat = int(parameters["chat_id"])
                result = {"message_id": server.next_message, "date": 1, "chat": {"id": chat, "type": "private"}}
                server.last_message = server.next_message
                server.next_message += 1
            elif method == "editMessageText":
                result = {"message_id": 1, "date": 1, "chat": {"id": 5, "type": "private"}}
            for name in ("chat_id", "message_id", "message_thread_id"):
                if name in parameters:
                    parameters[name] = int(parameters[name])
            server.requests.append({"method": method, **cleaned(parameters)})
            server.last_request = time.monotonic()
            server.news.notify_all()
        self.answer(json.dumps({"ok": True, "result": result}).encode())

    def read_chunks(self):
        data = b""
        while size := int(self.rfile.readline(), 16):
            data += self.rfile.read(size)
            self.rfile.readline()
        self.rfile.readline()
        return data

    def parts(self, body):
        head = b"Content-Type: " + self.headers["Content-Type"].encode() + b"\r\n\r\n"
        message = email.parser.BytesParser(policy=email.policy.HTTP).parsebytes(head + body)
        found = {}
        for part in message.iter_parts():
            name, file = part.get_param("name", header="content-disposition"), part.get_filename()
            data = part.get_payload(decode=True)
            if file is None:
                found[name] = data.decode()
            elif len(data) < 4000:
                found[name] = {"name": file, "text": data.decode()}
            else:
                found[name] = {"name": file, "length": len(data), "md5": hashlib.md5(data).hexdigest()}
        return found

    def answer(self, body):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


class Indexer(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        kind = urllib.parse.parse_qs(url.query)["t"][0]
        body = (HERE.parent / "compat/indexer" / f'{url.path.split("/")[1]}.{kind}.xml').read_bytes()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def serve(handler):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def record(binary, name, scenario):
    telegram, indexer = serve(Telegram), serve(Indexer)
    telegram.updates, telegram.requests, telegram.news = [], [], threading.Condition()
    telegram.next_message, telegram.last_message, telegram.last_request = 1, 0, time.monotonic()
    with socket.create_server(("127.0.0.1", 0)) as probe:
        port = probe.getsockname()[1]
    ports = {"INDEXER_PORT": str(indexer.server_port), "HTTP_PORT": str(port)}
    with tempfile.TemporaryDirectory() as tmp:
        known = {**ports, "DIR": tmp}

        def with_places(value):
            text = json.dumps(value)
            for place, known_value in known.items():
                text = text.replace(place, known_value)
            return json.loads(text)

        config = {"HostTG": f"http://127.0.0.1:{telegram.server_port}", "HostWeb": "http://ts.local:8090", **scenario["config"]}
        pathlib.Path(tmp, "tg.cfg").write_text(json.dumps(config))
        pathlib.Path(tmp, "settings.json").write_text(json.dumps({"BitTorr": with_places(SETTINGS)}))
        log = open(f"{tmp}/log", "wb")
        server = subprocess.Popen([binary, "-d", tmp, "-i", "127.0.0.1", "-p", str(port), "-T", "T:K"], stdout=log, stderr=log)
        steps = []
        try:
            while not telegram.requests:
                time.sleep(0.1)
            wait_until_quiet(telegram, 2)  # at the start unknown torrents are deleted from the cache
            Show.write_cache(f"{tmp}/cache")
            steps.append({"name": "start", "requests": telegram.requests})
            for number, (step, update) in enumerate(scenario["steps"], 1):
                last = telegram.last_message
                with telegram.news:
                    telegram.requests, telegram.next_message, telegram.last_request = [], number * 100, time.monotonic()
                    sent = json.loads(json.dumps(with_places(update)).replace('"LAST"', str(last)))
                    telegram.updates = [{"update_id": number, **sent}]
                    telegram.news.notify_all()
                    telegram.news.wait_for(lambda: telegram.requests, REACTION)
                wait_until_quiet(telegram, SLOW_STEPS.get(step, QUIET))
                if server.poll() is not None:
                    raise RuntimeError(f"stopped after {step}: " + pathlib.Path(tmp, "log").read_text()[-2000:])
                steps.append({"name": step, "update": update, "requests": telegram.requests})
        finally:
            server.kill()
            server.wait()
        text = json.dumps({"name": name, "config": scenario["config"], "settings": SETTINGS, "torrent": Show.FILE.decode("latin-1"), "steps": steps}, ensure_ascii=False)
        for place, value in known.items():
            text = text.replace(value, place)
    return json.loads(text)


def wait_until_quiet(telegram, seconds):
    while time.monotonic() - telegram.last_request < seconds:
        time.sleep(0.02)


def main():
    binary = str(pathlib.Path(sys.argv[1]).resolve())
    with concurrent.futures.ThreadPoolExecutor() as pool:
        results = list(pool.map(lambda name: record(binary, name, SCENARIOS[name]), SCENARIOS))
    file = pathlib.Path(sys.argv[2]) if len(sys.argv) > 2 else HERE / "golden.json"
    file.write_text(json.dumps(results, ensure_ascii=False, indent=1) + "\n")
    print(collections.Counter(request["method"] for result in results for step in result["steps"] for request in step["requests"]))


main()
