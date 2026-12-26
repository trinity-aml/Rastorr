#!/usr/bin/env python3
"""Records answers of the Go server into golden.json, which tests/compat.rs replays.

Usage, without network access so that nothing depends on it:

    unshare -rn sh -c 'ip link set lo up; tests/compat/record.py path/to/go/TorrServer [scenario...]'

Files of a scenario: "@name" is a file of this folder, "@deflate:name" the same compressed, and
"@cache:name:hash" the data of a torrent of this script.
"""

import concurrent.futures
import hashlib
import html
import http.server
import json
import os
import pathlib
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
import zlib

from torrents import FILM_NAMES, TORRENTS, Film, Show

HERE = pathlib.Path(__file__).resolve().parent
UI = HERE.parent.parent / "server/web/pages/template/pages"
HOST = "ts.local:8090"
HASH = "18b51b5fb4c93a24861820fefc1d6b274fa849b9"
AUTH = {"Authorization": "Basic dTpw"}  # u:p
FORM = {"Content-Type": "application/x-www-form-urlencoded"}
LAMPA = {"Origin": "http://lampa.mx"}


def get(path, headers=None, method="GET", port="http"):
    return {"port": port, "method": method, "path": path, "headers": headers or {}, "body": ""}


def post(path, body, headers=None):
    if not isinstance(body, str):
        body = json.dumps(body, ensure_ascii=False)
    return {**get(path, headers, "POST"), "body": body}


def settings(**values):
    return post("/settings", {"action": "set", "sets": values})


GET_SETTINGS = post("/settings", {"action": "get"})
VIEWED = post("/viewed", {"action": "list"})
TORRENT_SETTINGS = {
    "CacheSize": 67108864, "ReaderReadAHead": 95, "PreloadCache": 50, "UseDisk": True, "TorrentsSavePath": "DIR/cache",
    "ConnectionsLimit": 25, "TorrentDisconnectTimeout": 30, "DisableUPNP": True, "DisableDHT": True, "RetrackersMode": 0,
    "StoreSettingsInJson": True, "ResponsiveMode": True,
}


def upload(headers=None, torrent=Show, **fields):
    """The body has one character for every byte."""
    body = b""
    for name, value in fields.items():
        body += f'--XX\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n{value}\r\n'.encode()
    body += b'--XX\r\nContent-Disposition: form-data; name="file"; filename="t.torrent"\r\n'
    body += b"Content-Type: application/octet-stream\r\n\r\n" + torrent.FILE + b"\r\n--XX--\r\n"
    headers = {"Content-Type": "multipart/form-data; boundary=XX", **(headers or {})}
    return {**post("/torrent/upload", body.decode("latin-1"), headers), "binary": True}


def after(seconds, request):
    return {**request, "sleep": seconds}


def torrents(action, headers=None, **values):
    return post("/torrents", {"action": action, **values}, headers)


def stream(parameters, headers=None, method="GET", name="/x"):
    return get(f"/stream{name}?link={Show.HASH}{parameters}", headers, method)


def ranged(value, **headers):
    return stream("&index=3&play", {"Range": value, **headers})


LIST = torrents("list")
GET_SHOW = torrents("get", hash=Show.HASH)
UNKNOWN = "c" * 40
SHOW_FILES = {"settings.json": json.dumps({"BitTorr": TORRENT_SETTINGS}), "cache": f"@cache:show:{Show.HASH}"}
FILM_FILES = {**SHOW_FILES, "cache": f"@cache:film:{Film.HASH}"}
INDEXERS = [{"Host": f"127.0.0.1:INDEXER_PORT/{path}", "Key": "k&y", "Name": path, **other} for path, other in [
    ("ok/", {}), ("missing", {}), ("odd", {}), ("error", {}), ("ok/api/", {"CatType": "manual", "Categories": "1,2"}),
    ("ok", {"CatType": "manual"}), ("ok", {"CatType": "all", "Categories": "3"}), ("ok", {"Key": ""})]]


def subs(video, parameters="", headers=None, hash=Film.HASH):
    return get(f"/subs/{hash}/{video}{parameters}", headers)


def test_indexer(path):
    return post("/torznab/test", {"host": f"http://127.0.0.1:INDEXER_PORT/{path}", "key": "k"})


MCP = {"Host": "127.0.0.1:8090", "Content-Type": "application/json", "Accept": "application/json, text/event-stream"}
MODERN = "2026-07-28"


def mcp(method, params=None, headers=None, id=1):
    message = {"jsonrpc": "2.0", "id": id, "method": method, "params": params}
    return post("/mcp", {k: v for k, v in message.items() if v is not None}, {**MCP, **(headers or {})})


def tool(name, headers=None, **arguments):
    return mcp("tools/call", {"name": name, "arguments": arguments}, headers)


def modern(method, params=None, headers=None, version=MODERN, capabilities={}):
    """A request as it is since 2026-07-28."""
    meta = {"io.modelcontextprotocol/protocolVersion": version, "io.modelcontextprotocol/clientCapabilities": capabilities}
    params = {**(params or {}), "_meta": {k: v for k, v in meta.items() if v is not None}}
    name = {"Mcp-Name": params.get("name", params.get("uri"))} if "name" in params or "uri" in params else {}
    return mcp(method, params, {"Mcp-Protocol-Version": version, "Mcp-Method": method, **name, **(headers or {})})


def initialize(version):
    return mcp("initialize", {"protocolVersion": version, "capabilities": {}, "clientInfo": {"name": "x", "version": "1"}})


SEARCHES = [get(path) for path in ("/search/?query=matrix", "/torznab/search/?query=x")]
TAG = '"%s"' % f"{Show.HASH}/Show/Show.S01E10.mkv".encode().hex()

PAGES = ["/"] + sorted("/" + str(p.relative_to(UI)) for p in UI.rglob("*") if p.is_file())
WAF = {"whitelist": "", "blacklist": "", "referers": ""}

def dav(method, path="/dav", body="", **headers):
    return {**get(path, {name.replace("_", "-").title(): value for name, value in headers.items()}, method), "body": body}


def propfind(path, inner, depth="0"):
    return dav("PROPFIND", path, f'<?xml version="1.0"?><propfind xmlns="DAV:" xmlns:n="n:x">{inner}</propfind>', depth=depth)


def proppatch(path, inner):
    return dav("PROPPATCH", path, f'<D:propertyupdate xmlns:D="DAV:" xmlns:n="n:x">{inner}</D:propertyupdate>')


def lock(path, inner="<lockscope><exclusive/></lockscope><locktype><write/></locktype><owner> <a>b</a>&amp;</owner>", **headers):
    return dav("LOCK", path, f'<lockinfo xmlns="DAV:">{inner}</lockinfo>', **headers)


def copy(target, method="COPY", source="/dav/movie/Show", **headers):
    return dav(method, source, destination=target, **headers)


def msx_param(value):
    return post("/msx/start.json", value)


def msx_trn(data, parameters="", headers=None):
    return post(f"/msx/trn{parameters}", data, headers)


def proxy(target, *headers, method="GET", body="", **sent):
    """Through /msx/proxy to a page that tells what it was asked, see `Indexer`."""
    query = "".join("&header=" + urllib.parse.quote(header) for header in headers)
    url = target if "//" in target else f"http://127.0.0.1:INDEXER_PORT/{target}"
    return {**get(f"/msx/proxy?url={urllib.parse.quote(url)}{query}", sent, method), "body": body}


MSX_REQUESTS = [
    get("/msx"), get("/msx/"), get("/msx/nope"), get("/msx/start.json"), get("/msx/start.json", method="HEAD"),
    get("/msx/start.json", {"Host": "[::1]:1", "X-Forwarded-Proto": "https"}), *map(msx_param, ["", "{", "5", "null", "{}"]), get("/msx/start.json"),
    msx_param('"menu:x@{SERVER} <&>" tail'), get("/msx/start.json"), msx_param('""'), get("/msx/start.json"),
    get("/msx/trn"), get(f"/msx/trn?hash={Show.HASH}"), msx_trn({"data": Show.HASH}), upload(), torrents("get", hash=Show.HASH),
    get(f"/msx/trn?hash={Show.HASH}"), upload(save="1"), after(1, get(f"/msx/trn?hash={Show.HASH}")), get(f"/msx/trn?hash={Show.HASH.upper()}"),
    msx_trn("", f"?hash={Show.HASH}"), msx_trn("", f"?hash={UNKNOWN}"), msx_trn({"data": f"a:b:{Show.HASH}"}), msx_trn({"DATA": Show.HASH}, headers=LAMPA),
    msx_trn({"data": f"x:{UNKNOWN}"}), *map(msx_trn, ["", "{", "[]", "null", "{}", {"data": 5}, {"data": ""}]),
    torrents("drop", hash=Show.HASH), msx_trn({"data": Show.HASH}),
    get("/msx/proxy"), get("/msx/proxy?url="), proxy("http://[::1/"), proxy("//nope"), proxy("ftp://127.0.0.1/"), proxy("http://127.0.0.1:1/"), proxy("echo?a=b%20c"),
    proxy("echo", "X-One: 1", "X-One:2", "x-two:a:b", "X-Three", "User-Agent: my agent", "Host: other", x_mine="not sent"), proxy("echo", "X y: 1"),
    proxy("echo?status=404&type=image/png"), proxy("echo?type="), proxy("redirect"), proxy("echo", method="HEAD"), proxy("echo", method="OPTIONS"),
    *(proxy("echo", "X-One: 1", method=method, body="some <text>") for method in ("POST", "PUT", "PATCH", "DELETE")),
    proxy("redirect", method="POST", body="x"), proxy("echo", Origin="http://lampa.mx"), proxy("echo", method="FOO"),
    get("/msx/imdb"), get("/msx/imdb/"), get("/msx/imdb/tt1"), get("/msx/imdb/tt1.json"), get("/msx/imdb/a/b"),
]
SHARED = {"settings.json": json.dumps({"BitTorr": TORRENT_SETTINGS}), "shared/a.txt": "0123456789", "shared/b c&'\"<ы>.srt": "x", "shared/sub/page": "<html>",
          "shared/sub/none": "", "shared/site/index.html": "<b>index</b>", "shared/site/z.zzz": "\x00\x01"}
FILES_REQUESTS = [
    get("/files"), get("/files/"), get("/files", method="HEAD"), *(post("/files", body) for body in ("", "{", "5", '"DIR/nope"', '"DIR/shared/a.txt"')),
    get("/files"), post("/files", '"DIR/shared"'), get("/files"), get("/files/"), get("/files/", method="HEAD"), get("/files/a.txt"),
    get("/files/a.txt", method="HEAD"), get("/files/a.txt", {"Range": "bytes=2-4"}), get("/files/a.txt", {"Range": "bytes=2-4,-1"}),
    get("/files/a.txt", {"Range": "bytes=99-"}), get("/files/a.txt", {"If-Modified-Since": "Fri, 01 Jan 2100 00:00:00 GMT"}), get("/files/a.txt/"),
    get("/files/b%20c&'%22%3C%D1%8B%3E.srt"), get("/files/sub"), get("/files/sub?x=1"), get("/files/sub/"), get("/files/sub/page"), get("/files/sub/none"),
    get("/files/site/"), get("/files/site"), get("/files/site/index.html"), get("/files/site/index.html?x"), get("/files/site/z.zzz"), get("/files/nope"),
    get("/files/nope/"), get("/files//sub/"), get("/files/%2e%2e/settings.json"), get("/files/sub/%2e%2e/a.txt"), get("/files/..%2fsettings.json"), get("/files/a%00b"),
    get("/files/a.txt", method="POST"), get("/files/", LAMPA), post("/files", '"DIR/shared/sub"'), get("/files/"), post("/files", '"DIR/nope"'), get("/files"),
    post("/files", '"DIR/shared"'), post("/files", "null"), get("/files"), get("/files/"),
]
MSX_ADDRESSES = [get("/msx/"), get("/msx/start.json"), msx_param('"x"'), get("/msx/trn"), msx_trn("{}"), get("/msx/proxy"), get("/msx/imdb/x"),
                 get("/files"), get("/files/"), get("/files/x"), post("/files", '""')]

def dlna(path, headers=None, method="GET", body=""):
    return {**get(path, {"Host": "192.168.1.5:1", **(headers or {})}, method), "body": body, "port": "dlna"}


def soap(action, arguments="", service="schemas-upnp-org:service:ContentDirectory:1", headers=None, body=None):
    urn = f"urn:{service}"
    text = (f'<?xml version="1.0" encoding="utf-8"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" '
            f's:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{action} xmlns:u="{urn}">{arguments}</u:{action}></s:Body></s:Envelope>')
    headers = headers if headers is not None else {"SOAPACTION": f'"{urn}#{action}"', "Content-Type": 'text/xml; charset="utf-8"'}
    return dlna("/ctl", headers, "POST", text if body is None else body)


def browse(id, flag="BrowseDirectChildren", start=0, count=0, **options):
    return soap("Browse", f"<ObjectID>{html.escape(id)}</ObjectID><BrowseFlag>{flag}</BrowseFlag><Filter>*</Filter><StartingIndex>{start}</StartingIndex>"
                          f"<RequestedCount>{count}</RequestedCount><SortCriteria></SortCriteria>", **options)


def subscribe(callback, method="SUBSCRIBE", **headers):
    return dlna("/evt/ContentDirectory", {"CALLBACK": callback, "NT": "upnp:event", **headers}, method)


MANAGER, REGISTRAR = "schemas-upnp-org:service:ConnectionManager:1", "microsoft.com:service:X_MS_MediaReceiverRegistrar:1"
CALLBACK = "http://127.0.0.1:INDEXER_PORT/notify"
NOTIFIED = after(0.5, {**get("/notified"), "port": "indexer"})
DLNA_HASH = f"%2F{Show.HASH}"
DLNA_IDS = ["0", "/", "%2F", "%2FTR", "%2FTR%2F", "%2FTR%2Fmovie", "%2FTR%2FMOVIE", "%2FTR%2Fa%2Fb%20%26", "%2FTR%2Fnope", "%2FTR%2F", "%2FNT", DLNA_HASH, f"%2F{Film.HASH}",
            f"%2F{UNKNOWN}", f"%2F{Show.HASH.upper()}", DLNA_HASH + "%2FLD", DLNA_HASH + "%2FShow%2FShow.S01E2.mkv", "%2F1%2FLD", "%2Fx%20y%2B", "", "x", "..", "64"]
DLNA_REQUESTS = [
    dlna("/rootDesc.xml"), dlna("/rootDesc.xml", method="HEAD"), *(dlna(f"/scpd/{name}.xml") for name in ("ContentDirectory", "ConnectionManager", "X_MS_MediaReceiverRegistrar")),
    dlna("/scpd/ContentDirectory.xml", {"Range": "bytes=0-9"}), dlna("/scpd/ContentDirectory.xml", method="HEAD"), dlna("/deviceIcon/0"), dlna("/deviceIcon/1"),
    dlna("/deviceIcon/1", {"Range": "bytes=0-3"}), dlna("/icon?path=x"), browse("0"), browse("%2FTR"), browse("%2FTR%2Fmovie"),
    upload(category=" Movie ", title="A/b <c> \"д\" & 'e'", poster="http://p/x?a=1&b=<2>", save="1"), upload(torrent=Film, title="Film", category="a/b &", save="1"),
    {**torrents("add", link=f"magnet:?xt=urn:btih:{UNKNOWN}", title="0 unknown", category="movie", save_to_db=True), "unstable": True},
    after(1, browse("0")), *map(browse, DLNA_IDS[1:]), *(browse(id, "BrowseMetadata") for id in DLNA_IDS),
    browse("%2FTR", start=1), browse("%2FTR", start=9), browse("%2FTR", count=1), browse("%2FTR", start=1, count=5), browse("%2FTR", start="x"), browse("%2FTR", start=""), browse("%2FTR", start=" 1 "),
    browse("0", "x"), browse("0", ""), soap("Browse"), browse(DLNA_HASH, headers={"SOAPACTION": '"urn:schemas-upnp-org:service:ContentDirectory:2#Browse"', "Host": "tv.local"}),
    browse(DLNA_HASH, headers={"SOAPACTION": '"urn:schemas-upnp-org:service:ContentDirectory:1#Browse"', "Host": "[fd00::1]:9080"}),
    torrents("drop", hash=Show.HASH), browse(DLNA_HASH), browse(DLNA_HASH, "BrowseMetadata"), browse(DLNA_HASH + "%2FLD"), browse(DLNA_HASH),
    *map(soap, ("GetSystemUpdateID", "GetSortCapabilities", "GetSearchCapabilities", "X_GetFeatureList", "X_SetBookmark", "Search", "nope")),
    *(soap(action, service=MANAGER) for action in ("GetProtocolInfo", "GetCurrentConnectionIDs")),
    *(soap(action, service=REGISTRAR) for action in ("IsAuthorized", "IsValidated", "RegisterDevice", "x")), soap("x", service="schemas-upnp-org:service:x:1"),
    soap("x", service="nope"), soap("x", headers={}), *(soap("GetSortCapabilities", body=body) for body in ("", "x")), dlna("/ctl"),
    subscribe(f"<{CALLBACK}?a=b>", TIMEOUT="Second-1801"), NOTIFIED, subscribe("", SID="uuid:x"), subscribe("", "UNSUBSCRIBE", SID="uuid:x"),
    torrents("rem", hash=Show.HASH), torrents("rem", hash=UNKNOWN), after(1, browse("%2FTR")), torrents("wipe"), after(1, browse("%2FTR")),
]

ZZZ = "/dav/movie/Show/%D0%A2%D0%B5%D1%81%D1%82%20&.zzz"
SRT = "/dav/movie/Show/Show.S01E2.rus.srt"
MKV = "/dav/movie/Show/Show.S01E2.mkv"
DAV = f"http://{HOST}/dav"
DAV_REQUESTS = [
    dav("PROPFIND", depth="1"), dav("OPTIONS"), dav("GET"), upload(category="movie", title="Show"), after(1, dav("PROPFIND", depth="infinity")),
    dav("PROPFIND", "/dav/"), dav("PROPFIND", "/dav/movie", depth="1"), dav("PROPFIND", "/dav/movie/Show/", depth="1"), dav("PROPFIND", MKV),
    dav("PROPFIND", ZZZ, depth="1"), dav("PROPFIND", "/dav/./movie//Show/../Show"), dav("PROPFIND", "/dav/nope"), dav("PROPFIND", "/dav/movie/Show/x"),
    dav("PROPFIND", depth="2"), propfind("/dav", ""), propfind("/dav", "<propname/>"), propfind(ZZZ, "<propname/>"),
    propfind(ZZZ, "<allprop/><include><n:a/><creationdate/><displayname/></include>"),
    *(propfind(path, "<prop><n:a/><getetag/><creationdate/><b xmlns=''/><displayname/><resourcetype/><getcontentlength/><lockdiscovery/></prop>")
      for path in ("/dav", "/dav/movie", "/dav/movie/Show", MKV)),
    propfind(MKV, "<prop><displayname/><displayname/></prop><prop><n:b/></prop>"),
    propfind("/dav", "<prop/>"), propfind("/dav", "<prop><displayname>1</displayname></prop>"), propfind("/dav", "<include><n:a/></include>"),
    propfind("/dav", "<allprop/><propname/>"), propfind("/dav", "<nope/>"), dav("PROPFIND", body="x"), dav("PROPFIND", body="<a/>"),
    dav("PROPFIND", body="<propfind><allprop/></propfind>"), dav("PROPFIND", body=" "), dav("PROPFIND", "/dav/nope", "x", depth="2"),
    *(dav("OPTIONS", path) for path in ("/dav/movie/Show", MKV, "/dav/nope")), dav("OPTIONS", origin="http://x"),
    dav("OPTIONS", "/dav", origin="http://x", access_control_request_method="PROPFIND"),
    dav("GET", MKV), dav("GET", SRT), dav("GET", ZZZ), dav("HEAD", ZZZ), dav("POST", SRT), dav("GET", ZZZ, range="bytes=100-119"),
    dav("GET", ZZZ, range="bytes=5-6,-3"), dav("GET", ZZZ, range="bytes=999999-"), dav("HEAD", "/dav/movie"),
    dav("GET", "/dav/movie/Show"), dav("GET", "/dav/movie/Show/x"), dav("GET", "/dav/%2e%2e/movie"),
    dav("PUT", MKV, "x"), dav("PUT", "/dav/new", "x"), dav("DELETE", MKV), dav("DELETE", "/dav/new"), dav("MKCOL", "/dav/new"),
    dav("MKCOL", "/dav/movie"), dav("MKCOL", "/dav/new", "x"), dav("PATCH", MKV), dav("TRACE"), dav("FOO"), dav("FOO", MKV),
    dav("COPY"), copy("http://other/dav/x"), copy("/x"), copy("/dav"), copy("/dav/movie/Show"), copy("/dav/movie/new"), copy("/dav/movie/new", source="/dav/x"),
    copy(DAV + "/movie"), copy(DAV + "/movie", overwrite="F"), copy(DAV + "/movie", depth="1"), copy(DAV + "/x", depth="0"),
    dav("MOVE"), *(copy(DAV + target, "MOVE", **headers) for target, headers in [
        ("/new", {}), ("/movie", {}), ("/movie", {"overwrite": "T"}), ("/new", {"depth": "0"}), ("/new", {"depth": "infinity"})]),
    copy("/dav/new", "MOVE", source="/dav/x"),
    proppatch(MKV, "<D:set><D:prop><n:a>1</n:a></D:prop></D:set>"), proppatch("/dav/nope", ""), proppatch(MKV, ""), dav("PROPPATCH", MKV, "x"),
    proppatch(MKV, "<D:set><D:prop><n:a>1<n:b/></n:a><D:getetag>x</D:getetag><c/></D:prop></D:set><D:remove><D:prop><D:creationdate/></D:prop></D:remove>"),
    proppatch("/dav/movie/", "<D:set><D:prop><D:displayname>x</D:displayname></D:prop></D:set>"),
    proppatch(MKV, "<D:remove><D:prop><D:getetag>x</D:getetag></D:prop></D:remove>"), proppatch(MKV, "<D:x/>"), proppatch(MKV, "<D:set><D:prop/></D:set>"),
    lock("/dav/nope"), lock(MKV), lock(MKV), lock(SRT, timeout="Second-100, Infinite", depth="0"), lock("/dav/movie/Show"), lock("/dav/movie", depth="0"),
    lock(ZZZ, depth="1"), lock(ZZZ, timeout="x"), lock(ZZZ, "<lockscope><shared/></lockscope><locktype><write/></locktype>"), lock(ZZZ, ""),
    dav("LOCK", ZZZ, "x"), dav("LOCK", ZZZ), dav("LOCK", ZZZ, **{"if": "(<99>)"}), dav("LOCK", SRT, timeout="Second-7", **{"if": "(<TOKEN2>)"}),
    dav("PUT", MKV), dav("DELETE", MKV), dav("DELETE", MKV, **{"if": "(<TOKEN1>)"}), dav("DELETE", MKV, **{"if": "(<TOKEN2>)"}), dav("DELETE", MKV, **{"if": "x"}),
    dav("DELETE", MKV, **{"if": f"<{DAV}/x> (<TOKEN1>) <http://{HOST}{MKV}> (<TOKEN1>)"}), dav("DELETE", MKV, **{"if": f"<http://{HOST}/x> (<TOKEN1>)"}),
    copy(f"http://{HOST}{MKV}"), copy("/dav/x", "MOVE", MKV), proppatch(MKV, ""), dav("MKCOL", MKV), dav("GET", SRT, range="bytes=0-3"),
    dav("UNLOCK", MKV), dav("UNLOCK", MKV, lock_token="TOKEN1"), dav("UNLOCK", MKV, lock_token="<99>"), dav("UNLOCK", "/dav", lock_token="<TOKEN1>"),
    dav("UNLOCK", MKV, lock_token="<TOKEN1>"), dav("DELETE", MKV), lock("/dav"), dav("PUT", "/dav/x"),
    upload(torrent=Film, title=" Show\n", category="movie"), torrents("add", link=f"magnet:?xt=urn:btih:{UNKNOWN}", title="../x", category="a/b\\", save_to_db=True),
    after(1, propfind("/dav", "<prop><displayname/></prop>", "1")), propfind("/dav/movie", "<prop><displayname/></prop>", "1"),
    propfind("/dav/a_b_", "<prop><displayname/><getlastmodified/></prop>", "1"),
    propfind(f"/dav/movie/Show%20%5B{Film.HASH[:8]}%5D", "<prop><displayname/><getcontentlength/></prop>", "infinity"),
    settings(ShowFSActiveTorr=True), after(1, propfind("/dav", "<prop><resourcetype/></prop>", "1")), propfind("/dav/a_b_", "<prop><resourcetype/></prop>", "1"),
]

SCENARIOS = {
    "routes": dict(requests=[
        get("/echo"), get("/echo/"), get("/echo/?a=1&b=%20"), get("/echo", method="HEAD"), get("/echo", method="PUT"),
        get("/echo", method="OPTIONS"), post("/settings/", "{}"), get("/settings"), get("/nope"), get("/nope/"),
        get("/ssl"), get("/shutdownx"), get("/echo", LAMPA), get("/echo", {"Origin": "http://" + HOST}),
        get("/nope", LAMPA), get("/settings", {**LAMPA, "Access-Control-Request-Method": "POST"}, "OPTIONS"),
        get("/tmdb/settings"), get("/gst/settings"), post("/gst/settings", "{}"), get("/ssl/status"), get("/ssl/cert"),
        post("/ssl/selfsigned", ""), post("/ssl/regenerate", ""), post("/ssl/paths", "{}"), post("/ssl/upload", ""),
        get("/swagger"), get("/", {"If-None-Match": "*"}), get("/", {"If-None-Match": '"x"'}), get("/", method="HEAD"),
    ] + [get(page) for page in PAGES]),
    "settings": dict(requests=[
        GET_SETTINGS, post("/settings", ""), post("/settings", "{"), post("/settings", "[]"), post("/settings", {}),
        post("/settings", {"action": "zzz"}), post("/settings", {"action": "set"}), post("/settings", {"ACTION": "get"}),
        post("/settings", {"action": "set", "sets": {"CacheSize": "big"}}),
        settings(CacheSize=1, ReaderReadAHead=500, PreloadCache=300, connectionslimit=7, FriendlyName="Тест <&>",
                 EnableTorznabSearch=True, TorznabUrls=[{"Host": "http://h", "Key": "k", "Name": "n"}], Unknown=1),
        GET_SETTINGS, post("/settings", {"action": "def"}), GET_SETTINGS, settings(TrackTimecode=True), GET_SETTINGS,
        get("/storage/settings"), post("/storage/settings", ""), post("/storage/settings", "{}"),
        post("/storage/settings", {"settings": "xml"}), post("/storage/settings", {"viewed": "xml"}),
        post("/storage/settings", "", FORM), post("/storage/settings", "settings=json&viewed=zzz", FORM),
        post("/storage/settings", {"other": 1}), post("/storage/settings", "settings=json", FORM),
    ]),
    "viewed": dict(files={"config.db": "@config.db"}, requests=[
        VIEWED, get("/magnets"), get("/storage/settings"),
        post("/viewed", {"action": "set", "hash": HASH, "file_index": 3, "timecode": 12.5}),
        post("/viewed", {"action": "set", "hash": "a" * 40, "file_index": 1}),
        post("/viewed", {"action": "list", "hash": HASH}), post("/viewed", {"action": "list", "hash": "b" * 40}),
        post("/viewed", {"action": "rem", "hash": HASH, "file_index": 3}),
        post("/viewed", {"action": "list", "hash": HASH}), post("/viewed", {"action": "set", "file_index": 1}),
        post("/viewed", {"action": "rem"}), post("/viewed", {"action": "zzz"}), post("/viewed", ""),
        post("/viewed", {"action": "rem", "hash": "a" * 40, "file_index": 1}),
        post("/viewed", {"action": "list", "hash": "a" * 40}),
        post("/viewed", {"action": "rem", "hash": "a" * 40, "file_index": -1}),
        post("/viewed", {"action": "list", "hash": "a" * 40}),
    ]),
    "waf": dict(requests=[
        get("/waf"), post("/waf", ""), post("/waf", "{}"), post("/waf", {"whitelist": "", "referers": ""}),
        post("/waf", {**WAF, "whitelist": "# мой\n127.0.0.0/8\nnope", "referers": "bad.example\n*.x"}), get("/waf"),
        get("/echo", {"Referer": "https://bad.example/page"}), get("/echo", {"Referer": "https://a.bad.example"}),
        get("/echo", {"Origin": "https://bylampa.online"}), get("/echo", {"X-Lampa-Origin": "http://lampa.land"}),
        get("/nope", {"Referer": "https://bad.example/page"}), post("/waf", WAF), get("/waf"),
        post("/waf", {**WAF, "blacklist": "me:127.0.0.1"}), get("/waf"), get("/echo"),
    ]),
    "legacy lists": dict(
        files={"wip.txt": "# home\r\nlocal:127.0.0.1\r\n\r\n", "bip.txt": "\ufeff10.0.0.0/8\n"}, requests=[get("/waf")]),
    "read-only": dict(args=["--rdb"], files={"config.db": "@config.db", "settings.json": "{}"}, requests=[
        GET_SETTINGS, settings(CacheSize=99999999), GET_SETTINGS, post("/waf", WAF), get("/waf"),
        post("/viewed", {"action": "set", "hash": "a" * 40, "file_index": 1}), VIEWED,
        post("/storage/settings", {"settings": "json"}), get("/shutdown"), get("/shutdown/"), get("/echo"),
    ]),
    "accounts": dict(args=["--httpauth"], files={"accs.db": '{"u":"p"}'}, requests=[
        get("/echo"), get("/"), get("/", AUTH), GET_SETTINGS, get("/tmdb/settings", AUTH), get("/site.webmanifest"),
        get("/tmdb/settings", {"Authorization": "Basic eDp5"}), get("/tmdb/settings/"), get("/nope"), get("/magnets"),
        get("/tmdb/settings", LAMPA), get("/tmdb/settings", LAMPA, "OPTIONS"), get("/shutdown"),
    ]),
    "no accounts": dict(args=["--httpauth"], requests=[get("/echo"), get("/"), get("/tmdb/settings", AUTH)]),
    "torrents": dict(files=SHOW_FILES, requests=[
        LIST, post("/torrents", ""), post("/torrents", "{"), torrents("zzz"), torrents("add"), torrents("add", link="zz"),
        torrents("add", link="ftp://x/y"), torrents("add", link="magnet:?xt=urn:x"), torrents("get"), torrents("set"),
        torrents("rem"), torrents("drop"), torrents("get", hash=UNKNOWN), torrents("get", hash="zz"), GET_SHOW,
        torrents("set", hash=UNKNOWN), torrents("rem", hash=UNKNOWN), torrents("drop", hash="zz"), LIST,
        post("/torrent/upload", ""), post("/cache", ""), post("/cache", {"action": "get"}), post("/cache", {"action": "x"}),
        post("/cache", {"action": "get", "hash": UNKNOWN}), post("/cache", {"action": "get", "hash": "zz"}),
        upload(save="true", title="Мой <Show>", category="tv"), after(1.5, GET_SHOW), LIST,
        post("/cache", {"action": "get", "hash": Show.HASH}), post("/viewed", {"action": "list", "hash": Show.HASH}),
        after(0.5, stream("&index=3&play")), after(0.5, post("/viewed", {"action": "list", "hash": Show.HASH})),
        ranged("bytes=0-99"), ranged("bytes=100000-150000"), ranged("bytes=-100"), ranged("bytes=197000-"),
        ranged("bytes=999999999-"), ranged("bytes=0-9,100-109"), ranged("bytes=0-,0-"), ranged("bytes=9-1"), ranged("junk"),
        ranged("bytes=0-9", **{"If-Range": TAG}), ranged("bytes=0-9", **{"If-Range": '"x"'}),
        stream("&index=3&play", {"If-None-Match": TAG}), stream("&index=3&play", {"If-Match": '"x"'}),
        stream("&index=3&play", method="HEAD"), stream("&index=3&play", {"Range": "bytes=5-9"}, "HEAD"),
        stream("&index=3&play", {"getContentFeatures.dlna.org": "1"}), stream("&index=2&play"), stream("&index=4&play"),
        stream("&index=1&play", name=""), stream("&index=1&play", name="/"), stream("&index=1&play", name="/a/b.mkv"),
        stream("&index=99&play"), stream("&index=0&play"), stream("&index=x&play"), stream("&play"), stream(""), stream("&index=1"),
        stream("&index=1&stat"), stream("&index=1&preload&stat"), get("/stream"), get("/stream?play"), get("/stream?link=zz&play"),
        get("/stream?link=ftp%3A%2F%2Fx&play"), get("/stream", method="POST"),
        get(f"/play/{Show.HASH}/1"), get(f"/play/{Show.HASH}/1", {"Range": "bytes=7-9"}), get(f"/play/{Show.HASH}/1", method="HEAD"),
        get(f"/play/{Show.HASH}/99"), get(f"/play/{Show.HASH}/x"), get("/play/zz/1"), get(f"/play/{UNKNOWN}/1"),
        get(f"/play/{Show.HASH}"),
        stream("&m3u"), stream("&m3u", name="/a%20b"), stream("&m3u", name="/x.M3U8"), stream("&m3u&index=2"), stream("&m3u&index=99"),
        stream("&m3u&fromlast"), stream("&m3u", {"X-Forwarded-Proto": "https", "X-Forwarded-Host": "a.b"}), stream("&m3u", {"Range": "bytes=0-6"}),
        get("/playlist"), get(f"/playlist?hash={UNKNOWN}"), get(f"/playlist?hash={Show.HASH}"), get(f"/playlist/a?hash={Show.HASH}&fromlast"),
        get(f"/playlist/?hash={Show.HASH}&index=3"), get("/playlistall/all.m3u"), get("/playlistall/all.m3u?category=movie"),
        get("/playlistall/all.m3u?category=tv&search=%D0%9C%D0%9E%D0%99"), get("/playlistall/all.m3u?category=uncategorized"),
        get("/playlistall/"), get("/mediabase"), get("/mediabase", {"X-Forwarded-Proto": "https"}),
        get("/download/1", {"Range": "bytes=0-9"}), get("/download/1", method="HEAD"), get("/download/x"), get("/download/2"),
        torrents("set", hash=Show.HASH, title="New", category="movie"), GET_SHOW, torrents("set", hash=Show.HASH, data="mine"), GET_SHOW,
        torrents("add", link=Show.HASH, title="Other", save_to_db=True), after(0.5, GET_SHOW),
        torrents("drop", hash=Show.HASH), LIST, GET_SHOW, after(1.5, GET_SHOW), get(f"/playlist?hash={Show.HASH}"),
        torrents("drop", hash=Show.HASH), stream("&index=2&play"), torrents("rem", hash=Show.HASH), GET_SHOW, LIST,
        post("/viewed", {"action": "list", "hash": Show.HASH}),
        torrents("add", link=f"magnet:?xt=urn:btih:{UNKNOWN}&dn=A_b&tr=http%3A%2F%2F127.0.0.1%3A1%2Fx", title="", poster="x"),
        after(0.3, torrents("get", hash=UNKNOWN)), post("/cache", {"action": "get", "hash": UNKNOWN}), torrents("wipe"), LIST,
    ]),
    "merged playlists": dict(
        files={**SHOW_FILES, "settings.json": json.dumps({"BitTorr": {**TORRENT_SETTINGS, "MergeAllM3U": True}})},
        requests=[upload(save="true"), after(1, get("/playlistall/all.m3u")), torrents("drop", hash=Show.HASH), get("/playlistall/all.m3u"),
                  torrents("rem", hash=Show.HASH), get("/playlistall/all.m3u")]),
    "torrents for strangers": dict(args=["--httpauth"], files={**SHOW_FILES, "accs.db": '{"u":"p"}'}, requests=[
        LIST, stream("&index=1&play"), get(f"/play/{Show.HASH}/1"), upload(AUTH, save="true"),
        after(1, stream("&index=1&play")), get(f"/play/{Show.HASH}/2"), stream("&m3u"), stream("&index=1&stat"), stream("&index=1"),
        stream("&play"), stream("&index=1&stat", AUTH), get("/stream?link=http%3A%2F%2F127.0.0.1%3A1%2Fx&play"),
        get("/stream?link=http%3A%2F%2F127.0.0.1%3A1%2Fx"), get("/stream?play"), get("/stream"), get(f"/playlist?hash={Show.HASH}"),
        get("/playlistall/all.m3u"), get("/download/1"), get("/mediabase"), get("/stat"),
    ]),
    "subtitles": dict(files=FILM_FILES, requests=[
        subs(2), upload(torrent=Film), after(1, subs(2)), subs(4), subs(1), subs(3), subs(99), subs(0), subs("x"), subs(2, hash="zz"),
        subs(2, hash=UNKNOWN), subs(2, "/x"), subs(2, "?track="), subs(2, "?track=x"), subs(2, "?track=2"), subs(2, "?track=-1"),
        subs(2, "?track=1&format=srt"), subs(2, "?track=1&format="), subs(2, "?track=1&encoding=koi8-r"), {**subs(2), "method": "HEAD"},
    ] + [subs(video, f"?track={i + 1}{parameters}") for i, name in enumerate(FILM_NAMES) for video in (2, 4)
         if not name.endswith(".mkv") for parameters in ("", "&format=Original", "&encoding=CP1251", "&format=original&encoding=win1251")]),
    "subtitles for strangers": dict(args=["--httpauth"], files={**FILM_FILES, "accs.db": '{"u":"p"}'}, requests=[
        subs(2), upload(AUTH, Film), after(1, subs(2)), subs(2, "?track=1"), subs(2, hash="zz"), subs(2, hash="ftp%3Ax")]),
    "search": dict(files={"rutor.ls": "@deflate:rutor.json"}, requests=[
        *SEARCHES, settings(EnableRutorSearch=True, EnableTorznabSearch=True), after(1.5, get("/search/?query=matrix")),
        *(get(f"/search/{rest}") for rest in ("?query=%D0%B5%D0%BB%D0%BA%D0%B8", "x?query=the+MATRIX%2C+1999", "?query=matrix%252Breloaded",
                                             "?query=%D0%B2", "?query=", "", "?query=nothing", "?query=1080p+bdrip")),
        get("/search"), get("/search?query=matrix"), get("/torznab/search"), get("/torznab/search/?query=x"),
        settings(EnableTorznabSearch=True, TorznabUrls=INDEXERS), get("/search/?query=matrix"), get("/torznab/search/?query=a%20%D0%B1%26c"),
        *(get(f"/torznab/search/x?query=a&index={i}") for i in [*range(8), 99, -1, "x", ""]), get("/torznab/search/?query=%2525"),
        post("/torznab/test", ""), post("/torznab/test", "{"), *(test_indexer(path) for path in ("ok/api", "error", "odd", "missing")),
    ]),
    "search with accounts": dict(args=["--httpauth"], files={"accs.db": '{"u":"p"}'}, requests=[
        *SEARCHES, *({**request, "headers": AUTH} for request in SEARCHES), test_indexer("ok")]),
    "open search": dict(args=["--httpauth", "--searchwa"], files={"accs.db": '{"u":"p"}'}, requests=[*SEARCHES, test_indexer("ok")]),
    "mcp": dict(requests=[
        *(initialize(version) for version in ("2024-11-05", "2025-06-18", MODERN, "x")), mcp("ping"), mcp("ping", id="a"), mcp("tools/list"),
        mcp("prompts/list"), mcp("resources/list"), mcp("resources/templates/list"), mcp("resources/read", {"uri": "x://<y>"}),
        mcp("prompts/get", {"name": "y"}), mcp("completion/complete", {}), mcp("logging/setLevel", {"level": "info"}), mcp("server/discover"),
        mcp("resources/subscribe", {"uri": "x"}), mcp("resources/unsubscribe", {"uri": "x"}), mcp("subscriptions/listen", {"notifications": {}}),
        mcp("nope"), mcp("nope", id=None), mcp("notifications/initialized", id=None), mcp("notifications/initialized"), mcp("ping", id=None),
        mcp("tools/call"), mcp("tools/list", {"cursor": "x"}), tool("nope"), tool("list_torrents", x=1), tool("list_torrents", search=5),
        tool("mark_viewed", file_index=2.5), tool("mark_viewed"), tool("add_torrent", link="x", save="x"),
        modern("server/discover"), modern("tools/list"), modern("prompts/list"), modern("tools/list", {"cursor": "x"}), modern("nope"),
        modern("ping"), modern("initialize", {}), modern("logging/setLevel", {}), modern("resources/subscribe", {"uri": "x"}),
        modern("completion/complete", {}), modern("prompts/get", {"name": "y"}), modern("resources/read", {"uri": "x"}),
        modern("tools/call", {"name": "nope"}), modern("tools/call", {"name": "list_torrents", "arguments": {"x": 1}}),
        modern("tools/call", {"name": "list_torrents"}), modern("tools/call", {"name": "list_torrents"}, {"Mcp-Name": "=?base64?bGlzdF90b3JyZW50cw==?="}),
        modern("tools/call", {"name": "list_torrents"}, {"Mcp-Name": "=?base64?!?="}), modern("tools/call", {"name": "list_torrents"}, {"Mcp-Name": "x"}),
        modern("tools/list", headers={"Mcp-Method": "x"}), modern("tools/list", headers={"Mcp-Method": ""}), modern("tools/list", capabilities=None),
        modern("tools/list", headers={"Mcp-Protocol-Version": "2025-06-18"}), modern("tools/list", headers={"Mcp-Protocol-Version": ""}),
        modern("tools/list", version="2027-01-01"), modern("ping", version="2025-06-18"), mcp("ping", headers={"Mcp-Protocol-Version": MODERN}),
        modern("subscriptions/listen", {"notifications": {"promptsListChanged": True}}), modern("subscriptions/listen", {}),
        modern("notifications/initialized"), mcp("notifications/initialized", id=None, headers={"Mcp-Protocol-Version": MODERN}),
        get("/mcp", MCP), get("/mcp/", MCP), {**mcp("ping"), "path": "/mcp/x"}, {**mcp("ping"), "method": "PUT"}, mcp("ping", headers={"Host": HOST}),
        mcp("ping", headers={"Accept": "application/json"}), mcp("ping", headers={"Accept": "text/*, application/*;q=1"}),
        mcp("ping", headers={"Content-Type": "text/plain"}), mcp("ping", headers={"Mcp-Protocol-Version": "2020-01-01"}), post("/mcp", "", MCP),
        post("/mcp", "{}", MCP), post("/mcp", "[]", MCP), post("/mcp", '{"jsonrpc":"2.0","id":1,"result":{}}', MCP),
        post("/mcp", '{"jsonrpc":"2.0","id":2.5,"method":"ping"} x', MCP), mcp("ping", headers={"Last-Event-ID": "x"}),
        post("/mcp", '[{"jsonrpc":"2.0","id":1,"method":"ping"}]', MCP),
        post("/mcp", '[{"jsonrpc":"2.0","id":1,"method":"ping"}]', {**MCP, "Mcp-Protocol-Version": "2025-06-18"}),
    ]),
    "mcp tools": dict(files=SHOW_FILES, requests=[
        tool("get_server_info"), tool("get_server_info", {"X-Forwarded-Proto": "HTTPS, http", "X-Forwarded-Host": "a.b, c"}),
        tool("list_torrents"), tool("get_next_unwatched"), upload(save="true", title="Мой <Show>", category="tv"), after(1.5, tool("list_torrents")),
        *(tool("list_torrents", **filter) for filter in [{"category": "TV"}, {"category": "movie"}, {"search": "МОЙ"}, {"search": "x"}, {"category": "all"}]),
        tool("get_torrent", hash=Show.HASH), tool("get_torrent", hash=Show.HASH.upper()), tool("get_torrent", hash=UNKNOWN), tool("get_torrent", hash="zz"),
        *(tool("get_play_url", hash=Show.HASH, file_index=i) for i in (1, 4, 9, -1)), tool("get_playlist_url"), tool("get_playlist_url", hash="a b"),
        tool("get_playlist_url", category="tv & т"), tool("get_next_unwatched"), tool("mark_viewed", hash=Show.HASH, file_index=1, timecode=2.5),
        tool("get_next_unwatched"), tool("list_viewed"), tool("get_torrent", hash=Show.HASH), tool("mark_viewed", hash=Show.HASH, file_index=3),
        tool("get_next_unwatched"), tool("get_next_unwatched", query="show", category="movie"), tool("get_next_unwatched", hash=Show.HASH, category="movie"),
        tool("mark_viewed", hash=Show.HASH, file_index=0), tool("mark_viewed", hash="x", file_index=1), tool("unmark_viewed", hash=Show.HASH, file_index=1),
        tool("list_viewed", hash=Show.HASH), tool("unmark_viewed", hash=Show.HASH), tool("list_viewed", hash=Show.HASH), tool("list_viewed", hash="x"),
        tool("update_torrent", hash=Show.HASH, title="New", poster="http://x/<y>"), tool("update_torrent", hash=Show.HASH, category=""),
        tool("get_next_unwatched"), tool("get_next_unwatched", query="new"), tool("update_torrent", hash=UNKNOWN), tool("update_torrent", hash="x"),
        tool("add_torrent", link=f"magnet:?xt=urn:btih:{Show.HASH}&dn=A_b", category="movie"), tool("add_torrent", link=" "), tool("add_torrent", link="zz"),
        tool("drop_torrent", hash=UNKNOWN), tool("drop_torrent", hash="x"), tool("drop_torrent", hash=Show.HASH), tool("list_torrents"),
        # Go starts a saved torrent to remove it, and then it may stay; so let it start before
        tool("remove_torrent", hash="x"), GET_SHOW, after(1, tool("remove_torrent", hash=Show.HASH)), after(1, tool("remove_torrent", hash=Show.HASH)), tool("list_torrents"),
        tool("search_torrents", query=" "), tool("search_torrents", query="x"), tool("search_torrents", query="x", source="Rutor"),
        tool("search_torrents", query="x", source="torznab"), tool("search_torrents", query="x", source="y"),
    ]),
    "mcp search": dict(files={"rutor.ls": "@deflate:rutor.json"}, requests=[
        settings(EnableRutorSearch=True, EnableTorznabSearch=True, TorznabUrls=INDEXERS), after(1.5, tool("get_server_info")),
        *(tool("search_torrents", query="matrix", **more) for more in [{}, {"limit": 1}, {"limit": 0}, {"source": "rutor"}, {"source": "torznab"}]),
    ]),
    "mcp read-only": dict(args=["--rdb", "--httpauth"], files={"config.db": "@config.db", "settings.json": "{}", "accs.db": '{"u":"p"}'}, requests=[
        mcp("ping"), get("/mcp"), tool("get_server_info", AUTH), tool("add_torrent", AUTH, link=UNKNOWN), tool("update_torrent", AUTH, hash=HASH),
        tool("remove_torrent", AUTH, hash=HASH), tool("mark_viewed", AUTH, hash=HASH, file_index=1), tool("unmark_viewed", AUTH, hash=HASH),
        tool("list_torrents", AUTH)]),
    "webdav": dict(args=["--webdav"], files=SHOW_FILES, requests=DAV_REQUESTS),
    "no webdav": dict(requests=[dav("PROPFIND"), dav("OPTIONS"), get("/dav"), get("/dav/")]),
    "webdav for strangers": dict(args=["--httpauth", "--webdav"], files={"accs.db": '{"u":"p"}'}, requests=[dav("PROPFIND", depth="1"), dav("PUT", "/dav/x")]),
    "dlna": dict(files={"settings.json": json.dumps({"BitTorr": {**TORRENT_SETTINGS, "EnableDLNA": True, "FriendlyName": "Дом & <TV> \"1\""}})}, requests=DLNA_REQUESTS),
    "msx": dict(files=SHOW_FILES, requests=MSX_REQUESTS),
    "msx for strangers": dict(args=["--httpauth"], files={"accs.db": '{"u":"p"}'}, requests=MSX_ADDRESSES + [{**r, "headers": AUTH} for r in MSX_ADDRESSES]),
    "files": dict(files=SHARED, requests=FILES_REQUESTS),
    "files in a real folder": dict(files={"media/x": "1"}, requests=[get("/files"), get("/files/"), post("/files", '""'), get("/files/x")]),
    "files read-only": dict(args=["--rdb"], files={"settings.json": "{}", "shared/x": "1"}, requests=[
        post("/files", '"DIR/shared"'), get("/files"), get("/files/x"), post("/files", '""'), get("/files")]),
    "size limit": dict(args=["--maxsize", "50000"], files=SHOW_FILES, requests=[
        upload(), after(1, stream("&index=1&play")), stream("&index=2&play"), LIST]),
    "saved torrents": dict(args=["--rdb"], files={"config.db": "@config.db", "settings.json": SHOW_FILES["settings.json"]}, requests=[
        LIST, torrents("rem", hash=HASH), torrents("wipe"), torrents("set", hash=HASH, title="x"), LIST]),
    "https": dict(args=["--ssl"], requests=[
        get("/echo"), get("/echo", port="https"), get("/a%20b/%D0%B9?x=%26&y='z'", port="https"),
        get("/echo", method="HEAD", port="https"), {**post("/settings", "{}"), "port": "https"},
    ]),
    "force https": dict(args=["--ssl", "--force-https"], requests=[
        get("/echo"), get("/play/a/1"), get("/", {"Host": "ts.local"}), get("/", {"Host": "[::1]:80"}),
    ]),
    "http media": dict(args=["--ssl", "--force-https", "--http-media"], requests=[
        get("/echo"), get("/gst/settings"), get("/streamx"),
    ]),
}


def gst(body):
    return post("/gst/settings", body if isinstance(body, str) else json.dumps(body))


GST_SETTINGS = get("/gst/settings")
GST_CONFIG = {"GSTVersion": 1.2, "GSTPath": " /opt/gst ", "Source": " Play ", "MaxTasks": 3, "InactiveMinutes": 7, "AACBitrateKbps": 128, "AACChannels": 2,
              "AACSamplerate": 44100, "SegmentSeconds": 4, "SegmentDiff": 8, "Subtitles": True, "TranscodeH264": True, "TranscodeH265": True,
              "TranscodeAV1": True, "TranscodeVP9": True, "TranscodeVP8": True, "TranscodeAVI": True, "HDRToSDR": True, "HardwareAcceleration": True,
              "UseGPU": True, "X264Ultrafast": True, "VideoBitrate": 5000}
GST_UNKNOWN = ["remove", "remove?hash=x", "remove?id=x", "x", "x/y", "x/heartbeat", "x.tv/heartbeat", "x/probe", "x/master.m3u8", "x.tv/master.m3u8?index=1",
               "x/video.m3u8", "x/init.mp4", "x/seg", "x/seg/", "x/seg/1.m4s", "x/seg/a", "x/subs", "x/subs/", "x/subs/1.m3u8", "x/subs/1/1.vtt"]
# answers of servers with GStreamer, recorded with a binary that was built with `-tags gst`
GST_SCENARIOS = {
    "gst settings": dict(requests=[
        GST_SETTINGS, *map(gst, ["", "{", "[]", "5", "null", "{}", '{"config":null}', '{"action":"set"}', '{"action":"x"}', '{"action":"x","config":{}}', '{"action":5}',
                                 '{"action":null,"config":{"MaxTasks":2}}', '{"config":5}', '{"config":[]}', '{"config":{"MaxTasks":"1"}}', '{"config":{"Subtitles":1}}']),
        GST_SETTINGS, gst({"config": {}}), GST_SETTINGS, gst({"action": "set", "config": GST_CONFIG}), GST_SETTINGS,
        gst({"ACTION": "set", "Config": {"maxtasks": 4, "gstversion": 1.28, "unknown": 1, "HDRtoSDR": True}}), GST_SETTINGS,
        gst({"config": {name: -1 for name, value in GST_CONFIG.items() if type(value) is int}}), GST_SETTINGS, gst({"action": "def"}), GST_SETTINGS]),
    "gst saved": dict(files={"settings.json": json.dumps({"GStreamer": {"SegmentSeconds": 10, "Source": "x"}, "gst": {"SegmentSeconds": 5}})}, requests=[
        GST_SETTINGS, gst({"config": GST_CONFIG}), GST_SETTINGS]),
    "gst read-only": dict(args=["--rdb"], files={"settings.json": json.dumps({"gstreamer": GST_CONFIG})}, requests=[
        GST_SETTINGS, gst({"config": {}}), gst({"action": "def"}), gst({"action": "x"}), gst("{}"), GST_SETTINGS]),
    "gst for strangers": dict(args=["--httpauth"], files={"accs.db": '{"u":"p"}'}, requests=[
        GST_SETTINGS, gst({"action": "def"}), get("/gst/settings", AUTH), get("/gst/x/heartbeat"), get("/gst/remove?hash=x")]),
    "gst unknown": dict(requests=[
        *(get(f"/gst/{path}") for path in GST_UNKNOWN), *(get(f"/gst/{path}", method="HEAD") for path in ["echo", "settings", "x/probe", "x/seg/1.m4s", "x/seg/"]),
        post("/gst/echo", ""), post("/gst/x/heartbeat", ""), post("/gst/remove?hash=x", "")]),
}


def join_chunks(data):
    body = b""
    while True:
        size, _, data = data.partition(b"\r\n")
        if int(size, 16) == 0:
            return body
        body, data = body + data[: int(size, 16)], data[int(size, 16) + 2 :]


class Indexer(http.server.BaseHTTPRequestHandler):
    """Answers /name/api?t=x with the file name.x.xml of the folder `indexer`, and /echo with the request."""

    def echo(self):
        if self.headers["Transfer-Encoding"] == "chunked":
            body = b""
            while size := int(self.rfile.readline(), 16):
                body += self.rfile.read(size + 2)[:-2]
            self.rfile.readline()
        else:
            body = self.rfile.read(int(self.headers["Content-Length"] or 0))
        if self.path == "/redirect":
            self.send_response_only(302)
            self.send_header("Location", "/echo?type=a/b")
            self.end_headers()
            return
        query = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(self.path).query, keep_blank_values=True))
        headers = sorted(f"{k.lower()}: {v}\n" for k, v in self.headers.items() if k.lower().startswith("x-") or v == "my agent")
        answer = f"{self.command} {self.path}\n{''.join(headers)}\n".encode() + body
        self.send_response_only(int(query.get("status", 200)))
        self.send_header("Content-Type", query.get("type", "text/x"))
        self.send_header("Content-Length", str(len(answer)))
        self.send_header("X-Other", "not passed on")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(answer)

    do_POST = do_PUT = do_PATCH = do_DELETE = do_HEAD = do_OPTIONS = do_FOO = echo

    def do_NOTIFY(self):
        body = self.rfile.read(int(self.headers["Content-Length"])).decode()
        headers = sorted(f"{k.upper()}: {v}\n" for k, v in self.headers.items() if k.upper() in ("NT", "NTS", "SEQ", "CONTENT-TYPE", "SID"))
        self.server.notified = f"{self.path}\n{''.join(headers)}\n{body}"
        self.send_response_only(200)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_GET(self):
        if self.path.startswith(("/echo", "/redirect")):
            return self.echo()
        if self.path == "/notified":
            body = self.server.notified.encode()
            self.send_response_only(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        url = urllib.parse.urlsplit(self.path)
        file = HERE / "indexer" / f'{url.path.split("/")[1]}.{urllib.parse.parse_qs(url.query)["t"][0]}.xml'
        request = f'{self.path} {self.headers["User-Agent"]}'
        body = file.read_text().replace("REQUEST", html.escape(request)).encode() if file.exists() else b""
        self.send_response(200 if file.exists() else 503)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def exchange(port, request):
    headers = {"Host": HOST, "Connection": "close", **request["headers"]}
    body = request["body"].encode("latin-1" if request.get("binary") else "utf-8")
    time.sleep(request.get("sleep", 0))
    if body or request["method"] == "POST":
        headers["Content-Length"] = len(body)
    lines = [f'{request["method"]} {request["path"]} HTTP/1.1'] + [f"{k}: {v}" for k, v in headers.items()]
    with socket.create_connection(("127.0.0.1", port), timeout=10) as conn:
        conn.sendall("\r\n".join(lines).encode() + b"\r\n\r\n" + body)
        try:
            data = b"".join(iter(lambda: conn.recv(65536), b""))
        except TimeoutError as err:
            raise RuntimeError(f"no answer to {request}") from err
    head, _, body = data.partition(b"\r\n\r\n")
    status, *headers = head.decode().split("\r\n")
    headers = sorted(h for h in headers if not h.startswith(("Date:", "Connection:")))
    # answers of more than 2 KB have no length in Go
    if "Transfer-Encoding: chunked" in headers:
        body = join_chunks(body)
        headers = sorted([h for h in headers if h != "Transfer-Encoding: chunked"] + [f"Content-Length: {len(body)}"])
    # the boundary of several ranges is random
    boundary = re.search(rb"boundary=(\w+)", head)
    if boundary:
        body = body.replace(boundary[1], b"BOUNDARY")
        headers = [h.replace(boundary[1].decode(), "BOUNDARY") for h in headers]
    answer = {"status": int(status.split()[1]), "headers": headers}
    try:
        text = body.decode()
    except UnicodeDecodeError:
        text = None
    if text is None or (len(text) > 4000 and not text.startswith("<?xml")):
        answer["md5"] = hashlib.md5(body).hexdigest()
    else:
        answer["body"] = text
    return answer


def with_known_values(text):
    """The date, the process id and the number of a subscription change."""
    text = re.sub(r"Second-\d+", "Second-N", text)
    text = re.sub(r"uuid:[0-9a-f-]{36}(?=\\n|\")", "uuid:NEW", text.replace(time.strftime("%Y-%m-%d"), "TODAY"))
    return re.sub(r"<(Id|UpdateID)>\d+<", r"<\1>PID<", text)


def record(binary, number, name, scenario):
    ports = {"http": 21000 + number, "https": 22000 + number, "indexer": 23000 + number}
    indexer = http.server.ThreadingHTTPServer(("127.0.0.1", ports["indexer"]), Indexer)
    threading.Thread(target=indexer.serve_forever, daemon=True).start()
    args, files = scenario.get("args", []), scenario.get("files", {})
    with tempfile.TemporaryDirectory() as tmp:
        for file, text in files.items():
            if text.startswith("@cache:"):
                continue
            if text.startswith("@deflate:"):
                packer = zlib.compressobj(wbits=-15)
                pathlib.Path(tmp, file).write_bytes(packer.compress((HERE / text[9:]).read_bytes()) + packer.flush())
            elif text.startswith("@"):
                shutil.copy(HERE / text[1:], f"{tmp}/{file}")
            else:
                pathlib.Path(tmp, file).parent.mkdir(exist_ok=True, parents=True)
                pathlib.Path(tmp, file).write_text(text.replace("DIR", tmp), newline="")
        command = [binary, "-d", tmp, "-i", "127.0.0.1", "-p", str(ports["http"]), *args]
        if "--ssl" in args:
            command += ["--sslport", str(ports["https"])]
        log = tempfile.TemporaryFile()
        server = subprocess.Popen(command, stdout=log, stderr=log)
        try:
            for _ in range(300):
                try:
                    socket.create_connection(("127.0.0.1", ports["http"]), timeout=1).close()
                    break
                except OSError:
                    time.sleep(0.1)
            if files.get("cache"):
                time.sleep(1)  # at the start unknown torrents are deleted from the cache
                TORRENTS[files["cache"].split(":")[1]].write_cache(f"{tmp}/cache")
            port = re.search(rb"HTTP srv on .*:(\d+)", os.pread(log.fileno(), 1 << 20, 0))
            if port:
                ports["dlna"] = int(port[1])
            exchanges, tokens = [], []
            for r in scenario["requests"]:
                with_places = lambda text: text.replace("INDEXER_PORT", str(ports["indexer"])).replace("DIR", tmp)
                sent = {**r, "path": with_places(r["path"]), "body": with_places(r["body"]),
                        "headers": {name: with_places(value) for name, value in r["headers"].items()}}
                # TOKEN1 stands for the first lock of WebDAV
                for i, token in enumerate(tokens):
                    sent["headers"] = {k: v.replace(f"TOKEN{i + 1}", token) for k, v in sent["headers"].items()}
                answer = exchange(ports[r["port"]], sent)
                tokens += [h[13:-1] for h in answer["headers"] if h.startswith("Lock-Token: ")]
                text = json.dumps(answer).replace(tmp, "DIR")
                for i, token in enumerate(tokens):
                    text = text.replace(token, f"TOKEN{i + 1}")
                if r["port"] in ("dlna", "indexer"):
                    text = with_known_values(text)
                exchanges.append({**r, "answer": json.loads(text)})
        finally:
            server.terminate()
            server.wait(20)
            indexer.shutdown()
        saved = pathlib.Path(tmp, "settings.json")
        result = {"name": name, "args": args, "files": files, "exchanges": exchanges}
        if "--ssl" not in args and saved.exists():
            result["settings.json"] = saved.read_text().replace(tmp, "DIR")
    # ports are different in the test
    text = json.dumps(result, ensure_ascii=False)
    for kind, port in ports.items():
        text = re.sub(rf"\b{port}\b", f"{kind.upper()}_PORT", text)
    return json.loads(text)


def main():
    binary = str(pathlib.Path(sys.argv[1]).resolve())
    scenarios, file = (GST_SCENARIOS, "golden-gst.json") if "--gst" in sys.argv else (SCENARIOS, "golden.json")
    names = [name for name in sys.argv[2:] if name != "--gst"]
    known = {result["name"]: result for result in json.loads((HERE / file).read_text())} if names else {}
    with concurrent.futures.ThreadPoolExecutor() as pool:
        jobs = {name: pool.submit(record, binary, i, name, scenario) for i, (name, scenario) in enumerate(scenarios.items()) if name in (names or scenarios)}
        results = [jobs[name].result() if name in jobs else known[name] for name in scenarios]
    (HERE / file).write_text(json.dumps(results, ensure_ascii=False, indent=1) + "\n")
    print(sum(len(r["exchanges"]) for r in results), "exchanges recorded")


main()
