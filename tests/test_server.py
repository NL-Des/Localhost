#!/usr/bin/env python3
"""Suite de tests de bout en bout du serveur localhost.

Lance le binaire avec tests/test.conf, envoie de vraies requêtes HTTP sur
des sockets TCP (stdlib uniquement), affiche PASS/FAIL, puis arrête le serveur.

    cargo build --release
    python3 tests/test_server.py            # tous les tests
    python3 tests/test_server.py cgi upload # seulement les catégories citées
    python3 tests/test_server.py --fast     # sans les tests lents (timeouts)

À lancer depuis n'importe où : le script se place à la racine du dépôt.
Code de sortie 0 si tout passe, 1 sinon.
"""

import hashlib
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BINARY = ROOT / "target" / "release" / "localhost"
CONFIG = "tests/test.conf"
TMP = ROOT / "tests" / "tmp"
UPLOADS = TMP / "uploads"

HOST = "127.0.0.1"
PORT = 18080
PORT2 = 18081
TIMEOUT = 5.0

GREEN, RED, DIM, RESET = "\033[32m", "\033[31m", "\033[2m", "\033[0m"
if not sys.stdout.isatty():
    GREEN = RED = DIM = RESET = ""


# --------------------------------------------------------------------------
# Client HTTP minimal (octets bruts, pour pouvoir envoyer des requêtes fausses)
# --------------------------------------------------------------------------

class Response:
    def __init__(self, status, reason, headers, body):
        self.status = status
        self.reason = reason
        self.headers = headers  # liste de (nom en minuscules, valeur)
        self.body = body

    def header(self, name):
        name = name.lower()
        for key, value in self.headers:
            if key == name:
                return value
        return None

    def headers_all(self, name):
        name = name.lower()
        return [v for k, v in self.headers if k == name]

    def __repr__(self):
        return f"<{self.status} {self.reason}, {len(self.body)} octets>"


class Conn:
    """Une connexion TCP ; lit les réponses une par une (Content-Length)."""

    def __init__(self, port=PORT, timeout=TIMEOUT):
        self.sock = socket.create_connection((HOST, port), timeout=timeout)
        self.buf = b""

    def send(self, data):
        self.sock.sendall(data)

    def _fill(self):
        chunk = self.sock.recv(65536)
        if not chunk:
            raise ConnectionError("connexion fermée par le serveur")
        self.buf += chunk

    def read_response(self, head_only=False):
        while b"\r\n\r\n" not in self.buf:
            self._fill()
        head, self.buf = self.buf.split(b"\r\n\r\n", 1)
        lines = head.decode("latin-1").split("\r\n")
        match = re.match(r"HTTP/1\.[01] (\d{3}) ?(.*)", lines[0])
        if not match:
            raise ValueError(f"ligne de statut invalide : {lines[0]!r}")
        headers = []
        for line in lines[1:]:
            name, _, value = line.partition(":")
            headers.append((name.strip().lower(), value.strip()))
        resp = Response(int(match.group(1)), match.group(2), headers, b"")
        length = int(resp.header("content-length") or 0)
        if head_only:
            length = 0
        while len(self.buf) < length:
            self._fill()
        resp.body, self.buf = self.buf[:length], self.buf[length:]
        return resp

    def is_closed(self, wait=1.0):
        """Vrai si le serveur a fermé la connexion (EOF) dans le délai."""
        self.sock.settimeout(wait)
        try:
            return self.sock.recv(1) == b""
        except socket.timeout:
            return False
        except OSError:
            return True

    def close(self):
        self.sock.close()


def build(method, path, headers=None, body=b"", host="alpha.test", version="HTTP/1.1"):
    lines = [f"{method} {path} {version}"]
    if host is not None:
        lines.append(f"Host: {host}")
    for name, value in (headers or {}).items():
        lines.append(f"{name}: {value}")
    if body and not any(k.lower() in ("content-length", "transfer-encoding") for k in (headers or {})):
        lines.append(f"Content-Length: {len(body)}")
    return ("\r\n".join(lines) + "\r\n\r\n").encode("latin-1") + body


def request(method, path, headers=None, body=b"", port=PORT, host="alpha.test", timeout=TIMEOUT, **kw):
    conn = Conn(port, timeout)
    try:
        conn.send(build(method, path, headers, body, host, **kw))
        return conn.read_response(head_only=(method == "HEAD"))
    finally:
        conn.close()


def raw(data, port=PORT, timeout=TIMEOUT):
    conn = Conn(port, timeout)
    try:
        conn.send(data)
        return conn.read_response()
    finally:
        conn.close()


def get(path, **kw):
    return request("GET", path, **kw)


def chunked(body, size=7):
    out = b""
    for i in range(0, len(body), size):
        part = body[i:i + size]
        out += f"{len(part):x}\r\n".encode() + part + b"\r\n"
    return out + b"0\r\n\r\n"


def multipart(fields, boundary="----localhostTestBoundary7d3f"):
    """fields : liste de (nom, filename ou None, contenu en octets)."""
    out = b""
    for name, filename, content in fields:
        disp = f'form-data; name="{name}"'
        if filename is not None:
            disp += f'; filename="{filename}"'
        out += f"--{boundary}\r\nContent-Disposition: {disp}\r\n".encode()
        if filename is not None:
            out += b"Content-Type: application/octet-stream\r\n"
        out += b"\r\n" + content + b"\r\n"
    out += f"--{boundary}--\r\n".encode()
    return out, f"multipart/form-data; boundary={boundary}"


# --------------------------------------------------------------------------
# Mini cadre de test
# --------------------------------------------------------------------------

TESTS = []  # (catégorie, nom, fonction, lent)


def test(category, slow=False):
    def wrap(fn):
        TESTS.append((category, fn.__name__, fn, slow))
        return fn
    return wrap


class Fail(Exception):
    pass


def check(cond, msg):
    if not cond:
        raise Fail(msg)


def expect_status(resp, *codes):
    check(resp.status in codes, f"statut {resp.status}, attendu {' ou '.join(map(str, codes))}")


# --------------------------------------------------------------------------
# Statique
# --------------------------------------------------------------------------

@test("statique")
def fichier_200_avec_en_tetes():
    r = get("/style.css")
    expect_status(r, 200)
    check(r.body == (ROOT / "tests/www/style.css").read_bytes(), "contenu différent du fichier")
    check(r.header("content-type", ).startswith("text/css"), f"Content-Type {r.header('content-type')}")
    for name in ("content-length", "date", "server"):
        check(r.header(name), f"en-tête {name} absent")


@test("statique")
def index_de_dossier():
    r = get("/")
    expect_status(r, 200)
    check(b"ALPHA-INDEX" in r.body, "index.html non servi")
    check(r.header("content-type").startswith("text/html"), "Content-Type html attendu")
    r = get("/sub/")
    expect_status(r, 200)
    check(b"SUB-INDEX" in r.body, "index du sous-dossier non servi")


@test("statique")
def mime_json_et_texte():
    check(get("/data.json").header("content-type").startswith("application/json"), "MIME json")
    check(get("/files/hello.txt").header("content-type").startswith("text/plain"), "MIME txt")


@test("statique")
def fichier_absent_404():
    expect_status(get("/nexiste/pas.html"), 404)


@test("statique")
def dossier_sans_slash_301():
    r = get("/sub")
    expect_status(r, 301)
    check((r.header("location") or "").endswith("/sub/"), f"Location {r.header('location')}")


@test("statique")
def head_sans_corps():
    conn = Conn()
    try:
        conn.send(build("HEAD", "/style.css"))
        r = conn.read_response(head_only=True)
        expect_status(r, 200, 405, 501)
        # Rien ne doit suivre les en-têtes : la requête suivante répond normalement.
        conn.send(build("GET", "/files/hello.txt"))
        r2 = conn.read_response()
        expect_status(r2, 200)
        check(r2.body == b"HELLO-FILE\n", "corps inattendu après HEAD")
    finally:
        conn.close()


# --------------------------------------------------------------------------
# Sécurité
# --------------------------------------------------------------------------

@test("sécurité")
def traversee_brute():
    r = raw(b"GET /../../../../etc/passwd HTTP/1.1\r\nHost: alpha.test\r\n\r\n")
    expect_status(r, 400, 403, 404)
    check(b"root:" not in r.body, "/etc/passwd divulgué")


@test("sécurité")
def traversee_encodee():
    for path in ("/%2e%2e/%2e%2e/%2e%2e/etc/passwd", "/files/..%2f..%2f..%2f..%2fetc%2fpasswd",
                 "/files/%2E%2E/%2E%2E/%2E%2E/etc/passwd"):
        r = get(path)
        expect_status(r, 400, 403, 404)
        check(b"root:" not in r.body, f"/etc/passwd divulgué via {path}")


@test("sécurité")
def traversee_vers_autre_route():
    # Sortir de la racine /files ne doit pas permettre d'atteindre tests/test.conf.
    r = get("/files/../../test.conf")
    check(b"server {" not in r.body, "fichier hors racine divulgué")


@test("sécurité")
def nom_upload_malveillant():
    body, ctype = multipart([("file", "../../../evil_upload.txt", b"EVIL")])
    r = request("POST", "/upload/", {"Content-Type": ctype}, body)
    expect_status(r, 201, 400, 403)
    for p in (ROOT / "evil_upload.txt", ROOT / "tests" / "evil_upload.txt", TMP / "evil_upload.txt"):
        check(not p.exists(), f"fichier écrit hors du dossier d'upload : {p}")


# --------------------------------------------------------------------------
# Méthodes
# --------------------------------------------------------------------------

@test("méthodes")
def methode_non_autorisee_405_allow():
    r = request("DELETE", "/style.css")
    expect_status(r, 405)
    allow = r.header("allow") or ""
    check("GET" in allow, f"en-tête Allow incorrect : {allow!r}")
    expect_status(request("POST", "/", body=b"x"), 405)


@test("méthodes")
def methode_inconnue_501():
    expect_status(request("BREW", "/"), 501)


@test("méthodes")
def get_post_delete_autorises():
    r = request("POST", "/upload/methodes.txt", body=b"abc")
    expect_status(r, 201)
    expect_status(get("/upload/methodes.txt"), 200)
    expect_status(request("DELETE", "/upload/methodes.txt"), 204)
    expect_status(get("/upload/methodes.txt"), 404)


@test("méthodes")
def delete_cas_d_erreur():
    expect_status(request("DELETE", "/upload/absent.txt"), 404)
    (UPLOADS / "keep.txt").write_bytes(b"k")
    expect_status(request("DELETE", "/readonly/keep.txt"), 405)
    check((UPLOADS / "keep.txt").exists(), "fichier supprimé malgré la 405")
    (UPLOADS / "sousdossier").mkdir(exist_ok=True)
    expect_status(request("DELETE", "/upload/sousdossier"), 403, 409)
    check((UPLOADS / "sousdossier").is_dir(), "dossier supprimé")


# --------------------------------------------------------------------------
# Requêtes invalides
# --------------------------------------------------------------------------

def still_alive():
    r = get("/")
    check(r.status == 200, "le serveur ne répond plus normalement après la requête invalide")


@test("invalides")
def ligne_mal_formee_400():
    expect_status(raw(b"GARBAGE\r\n\r\n"), 400)
    expect_status(raw(b"GET /\r\nHost: x\r\n\r\n"), 400, 505)
    expect_status(raw(b"GET  / HTTP/1.1\r\nHost: x\r\n\r\n"), 400)
    still_alive()


@test("invalides")
def sans_host_400():
    expect_status(raw(b"GET / HTTP/1.1\r\n\r\n"), 400)
    # En HTTP/1.0, Host est facultatif.
    expect_status(raw(b"GET / HTTP/1.0\r\n\r\n"), 200)
    still_alive()


@test("invalides")
def version_inconnue():
    expect_status(raw(b"GET / HTTP/2.0\r\nHost: x\r\n\r\n"), 505)
    expect_status(raw(b"GET / FOO/1.1\r\nHost: x\r\n\r\n"), 400, 505)
    still_alive()


@test("invalides")
def en_tete_mal_forme():
    expect_status(raw(b"GET / HTTP/1.1\r\nHost: x\r\nSansDeuxPoints\r\n\r\n"), 400)
    still_alive()


@test("invalides")
def en_tetes_trop_longs():
    big = b"X-Big: " + b"a" * 20000 + b"\r\n"
    expect_status(raw(b"GET / HTTP/1.1\r\nHost: x\r\n" + big + b"\r\n"), 400, 431)
    still_alive()


@test("invalides")
def uri_trop_longue_414():
    expect_status(raw(b"GET /" + b"a" * 5000 + b" HTTP/1.1\r\nHost: x\r\n\r\n"), 414, 400, 431)
    still_alive()


@test("invalides")
def content_length_et_chunked_400():
    data = (b"POST /upload/x.txt HTTP/1.1\r\nHost: x\r\nContent-Length: 3\r\n"
            b"Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n")
    expect_status(raw(data), 400)
    still_alive()


@test("invalides")
def content_length_invalide_400():
    expect_status(raw(b"POST /upload/x.txt HTTP/1.1\r\nHost: x\r\nContent-Length: abc\r\n\r\n"), 400)
    expect_status(raw(b"POST /upload/x.txt HTTP/1.1\r\nHost: x\r\nContent-Length: -5\r\n\r\n"), 400)
    still_alive()


@test("invalides")
def octets_aleatoires():
    data = bytes(range(256)) * 4 + b"\r\n\r\n"
    conn = Conn()
    try:
        conn.send(data)
        try:
            r = conn.read_response()
            check(400 <= r.status < 600, f"statut {r.status} pour des octets aléatoires")
        except (ConnectionError, ValueError):
            pass  # fermeture directe acceptable
    finally:
        conn.close()
    still_alive()


@test("invalides")
def deconnexion_brutale():
    # Client qui coupe en plein milieu des en-têtes, puis au milieu d'un corps.
    for data in (b"GET / HTTP/1.1\r\nHo", b"POST /upload/cut.txt HTTP/1.1\r\nHost: x\r\nContent-Length: 1000\r\n\r\nabc"):
        s = socket.create_connection((HOST, PORT))
        s.sendall(data)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, b"\x01\x00\x00\x00\x00\x00\x00\x00")
        s.close()  # RST
    still_alive()


# --------------------------------------------------------------------------
# Corps : limite et chunked
# --------------------------------------------------------------------------

@test("corps")
def limite_corps_sous_et_sur():
    expect_status(request("POST", "/small/pile100.txt", body=b"a" * 100), 201)
    r = request("POST", "/small/trop101.txt", body=b"a" * 101)
    expect_status(r, 413)
    check(not (UPLOADS / "trop101.txt").exists(), "fichier écrit malgré la 413")


@test("corps")
def limite_413_sans_lire_le_corps():
    # Annonce 10 Mo sans les envoyer : la 413 doit arriver tout de suite.
    conn = Conn()
    try:
        conn.send(b"POST /small/gros.bin HTTP/1.1\r\nHost: x\r\nContent-Length: 10000000\r\n\r\n")
        expect_status(conn.read_response(), 413)
    finally:
        conn.close()
    still_alive()


@test("corps")
def limite_globale_du_serveur():
    # client_body_size 1M au niveau server, appliquée à /upload. On n'envoie
    # que les en-têtes : le serveur répond 413 sans attendre le corps (envoyer
    # le corps pendant qu'il ferme provoquerait un RST côté client).
    conn = Conn()
    try:
        conn.send(f"POST /upload/gros.bin HTTP/1.1\r\nHost: x\r\nContent-Length: {1024 * 1024 + 1}\r\n\r\n".encode())
        expect_status(conn.read_response(), 413)
    finally:
        conn.close()
    expect_status(request("POST", "/upload/pile1M.bin", body=b"z" * (1024 * 1024)), 201)


@test("corps")
def chunked_valide():
    data = os.urandom(5000)
    r = request("POST", "/upload/chunked.bin", {"Transfer-Encoding": "chunked"}, chunked(data, 333))
    expect_status(r, 201)
    check((UPLOADS / "chunked.bin").read_bytes() == data, "corps chunked mal décodé")


@test("corps")
def chunked_invalide_400():
    bad = b"zz\r\nabc\r\n0\r\n\r\n"
    expect_status(request("POST", "/upload/bad.bin", {"Transfer-Encoding": "chunked"}, bad), 400)
    bad = b"3\r\nabcdef\r\n0\r\n\r\n"  # taille annoncée fausse
    expect_status(request("POST", "/upload/bad2.bin", {"Transfer-Encoding": "chunked"}, bad), 400)
    still_alive()


@test("corps")
def chunked_au_dessus_de_la_limite_413():
    r = request("POST", "/small/chunk.txt", {"Transfer-Encoding": "chunked"}, chunked(b"b" * 150, 50))
    expect_status(r, 413)


@test("corps")
def corps_en_plusieurs_envois():
    data = b"0123456789" * 50
    conn = Conn()
    try:
        conn.send(f"POST /upload/lent.txt HTTP/1.1\r\nHost: x\r\nContent-Length: {len(data)}\r\n\r\n".encode())
        for i in range(0, len(data), 100):
            conn.send(data[i:i + 100])
            time.sleep(0.05)
        expect_status(conn.read_response(), 201)
    finally:
        conn.close()
    check((UPLOADS / "lent.txt").read_bytes() == data, "corps reçu par morceaux corrompu")


# --------------------------------------------------------------------------
# Upload
# --------------------------------------------------------------------------

@test("upload")
def multipart_binaire_aller_retour():
    data = os.urandom(300 * 1024) + b"\r\n--fake\r\n" + bytes(range(256))
    body, ctype = multipart([("titre", None, b"texte"), ("file", "image.bin", data)])
    r = request("POST", "/upload/", {"Content-Type": ctype}, body)
    expect_status(r, 201)
    location = r.header("location")
    check(location and location.startswith("/upload/"), f"Location {location!r}")
    back = get(location)
    expect_status(back, 200)
    check(hashlib.sha256(back.body).hexdigest() == hashlib.sha256(data).hexdigest(),
          "sha256 différent après aller-retour")


@test("upload")
def plusieurs_fichiers_et_pas_d_ecrasement():
    body, ctype = multipart([("a", "double.txt", b"UN"), ("b", "double.txt", b"DEUX")])
    expect_status(request("POST", "/upload/", {"Content-Type": ctype}, body), 201)
    contents = sorted(p.read_bytes() for p in UPLOADS.glob("double*.txt"))
    check(contents == [b"DEUX", b"UN"], f"fichiers obtenus : {contents}")


@test("upload")
def multipart_sans_fichier_400():
    body, ctype = multipart([("champ", None, b"valeur")])
    expect_status(request("POST", "/upload/", {"Content-Type": ctype}, body), 400)


@test("upload")
def post_brut_nom_genere():
    r = request("POST", "/upload/", {"Content-Type": "text/plain"}, b"brut")
    expect_status(r, 201)
    back = get(r.header("location") or "/")
    check(back.body == b"brut", "fichier au nom généré introuvable")


# --------------------------------------------------------------------------
# Redirections, autoindex, vhosts, ports, erreurs custom
# --------------------------------------------------------------------------

@test("redirections")
def redirection_301():
    r = get("/old")
    expect_status(r, 301)
    check(r.header("location") == "/", f"Location {r.header('location')!r}")


@test("redirections")
def redirection_302():
    r = get("/temp/quelquechose")
    expect_status(r, 302)
    check(r.header("location") == "/files/", f"Location {r.header('location')!r}")


@test("autoindex")
def autoindex_on():
    r = get("/files/")
    expect_status(r, 200)
    check(b"hello.txt" in r.body, "listing sans hello.txt")


@test("autoindex")
def autoindex_off_403():
    expect_status(get("/noindex/"), 403)


@test("autoindex")
def autoindex_echappe_html():
    (UPLOADS / "<b>x.txt").write_bytes(b"x")
    r = get("/upload/")
    expect_status(r, 200)
    check(b"<b>x.txt" not in r.body, "nom de fichier non échappé dans le listing")


@test("vhosts")
def server_name_differents_meme_port():
    check(b"ALPHA-INDEX" in get("/", host="alpha.test").body, "alpha.test")
    check(b"BETA-INDEX" in get("/", host="beta.test").body, "beta.test")
    check(b"BETA-INDEX" in get("/", host="beta.test:18080").body, "Host avec port")
    check(b"BETA-INDEX" in get("/", host="BETA.TEST").body, "Host insensible à la casse")


@test("vhosts")
def host_inconnu_serveur_par_defaut():
    check(b"ALPHA-INDEX" in get("/", host="inconnu.test").body, "le premier serveur doit répondre")


@test("multi-ports")
def deux_ports():
    check(b"ALPHA-INDEX" in get("/", port=PORT).body, f"port {PORT}")
    check(b"ALPHA-INDEX" in get("/", port=PORT2).body, f"port {PORT2}")
    # beta.test n'écoute que sur 18080 : sur 18081, c'est alpha qui répond.
    check(b"ALPHA-INDEX" in get("/", port=PORT2, host="beta.test").body, "vhost limité à son port")


@test("erreurs custom")
def page_404_personnalisee():
    r = get("/absent.html")
    expect_status(r, 404)
    check(b"CUSTOM-404" in r.body, "page 404 personnalisée non servie")


@test("erreurs custom")
def page_par_defaut_sinon():
    r = get("/absent.html", host="beta.test")
    expect_status(r, 404)
    check(b"CUSTOM-404" not in r.body and len(r.body) > 0, "beta.test doit servir la page par défaut")
    r = get("/noindex/")
    check(r.header("content-type", ).startswith("text/html") and r.body, "page 403 par défaut vide")


# --------------------------------------------------------------------------
# Cookies et sessions
# --------------------------------------------------------------------------

def visits(resp):
    m = re.search(rb"Visites : (\d+)", resp.body)
    check(m, "compteur absent de la page")
    return int(m.group(1))


@test("cookies")
def session_compteur():
    r1 = get("/session")
    expect_status(r1, 200)
    cookie = r1.header("set-cookie") or ""
    check(cookie.startswith("session_id="), f"Set-Cookie {cookie!r}")
    check("HttpOnly" in cookie, "cookie sans HttpOnly")
    sid = cookie.split(";")[0]
    check(visits(r1) == 1, "première visite ≠ 1")
    r2 = get("/session", headers={"Cookie": f"autre=1; {sid}"})
    check(visits(r2) == 2, "le compteur n'augmente pas")
    check(r2.header("set-cookie") is None, "nouveau cookie alors que la session existe")
    r3 = get("/session", headers={"Cookie": sid})
    check(visits(r3) == 3, "troisième visite ≠ 3")


@test("cookies")
def sessions_independantes_et_cookie_inconnu():
    a = get("/session").header("set-cookie").split(";")[0]
    get("/session", headers={"Cookie": a})
    r = get("/session", headers={"Cookie": "session_id=0000inconnu"})
    check(visits(r) == 1, "un cookie inconnu doit ouvrir une nouvelle session")
    check(r.header("set-cookie"), "pas de nouveau cookie pour un id inconnu")


# --------------------------------------------------------------------------
# CGI
# --------------------------------------------------------------------------

@test("cgi")
def cgi_get_query():
    r = get("/cgi-bin/hello.py?name=Ada")
    expect_status(r, 200)
    check(b"Bonjour, Ada" in r.body, "query string non transmise")


@test("cgi")
def cgi_env():
    r = get("/cgi-bin/env.py?x=1", headers={"Cookie": "c=2", "X-Test": "oui"})
    expect_status(r, 200)
    for needle in (b"REQUEST_METHOD=GET", b"QUERY_STRING=x=1", b"GATEWAY_INTERFACE=CGI/1.1",
                   b"SERVER_PROTOCOL=HTTP/1.1", b"HTTP_COOKIE=c=2", b"HTTP_X_TEST=oui",
                   b"SERVER_PORT=18080"):
        check(needle in r.body, f"{needle.decode()} absent de l'environnement")


@test("cgi")
def cgi_post_unchunked():
    body = b"nom=Ada&message=bonjour+le+monde"
    r = request("POST", "/cgi-bin/form.py", {"Content-Type": "application/x-www-form-urlencoded"}, body)
    expect_status(r, 200)
    check(f"Reçu : {len(body)} octet".encode() in r.body, "taille du corps reçu incorrecte")
    check(b"bonjour le monde" in r.body, "champ non décodé")


@test("cgi")
def cgi_post_chunked():
    body = b"nom=Chunk&message=" + b"x" * 1000
    r = request("POST", "/cgi-bin/form.py",
                {"Content-Type": "application/x-www-form-urlencoded", "Transfer-Encoding": "chunked"},
                chunked(body, 100))
    expect_status(r, 200)
    check(f"CONTENT_LENGTH = {len(body)}".encode() in r.body, "CONTENT_LENGTH absent ou faux en chunked")
    check(f"Reçu : {len(body)} octet".encode() in r.body, "corps chunked mal transmis au script")


@test("cgi")
def cgi_script_en_erreur_500():
    expect_status(get("/cgi-bin/crash.py"), 500, 502)
    still_alive()


@test("cgi")
def cgi_en_tetes_status_et_location():
    r = get("/cgi-bin/status.py")
    expect_status(r, 418)
    check("cgi=1" in " ".join(r.headers_all("set-cookie")), "Set-Cookie du script perdu")
    r = get("/cgi-bin/status.py?go=1")
    expect_status(r, 302)
    check(r.header("location"), "Location du script perdue")


@test("cgi")
def cgi_second_interpreteur_sh():
    r = get("/cgi-bin/hello.sh?a=b")
    expect_status(r, 200)
    check(b"QUERY_STRING=a=b" in r.body, "script shell")


@test("cgi")
def cgi_script_absent_404():
    expect_status(get("/cgi-bin/absent.py"), 404)


@test("cgi")
def cgi_pas_de_zombie():
    for _ in range(5):
        get("/cgi-bin/hello.py")
    time.sleep(1.5)
    zombies = [p for p in children_of(SERVER.pid) if proc_state(p) == "Z"]
    check(not zombies, f"processus zombies : {zombies}")


@test("cgi", slow=True)
def cgi_timeout_boucle_infinie():
    start = time.monotonic()
    r = get("/cgi-bin/loop.py", timeout=30)
    expect_status(r, 504, 500)
    check(time.monotonic() - start < 25, "délai trop long")
    time.sleep(1.5)
    check(not children_of(SERVER.pid), "le script n'a pas été tué")


@test("cgi", slow=True)
def cgi_client_parti_pendant_le_script():
    conn = Conn()
    conn.send(build("GET", "/cgi-bin/loop.py"))
    time.sleep(0.5)
    conn.close()
    still_alive()
    deadline = time.monotonic() + 15
    while children_of(SERVER.pid) and time.monotonic() < deadline:
        time.sleep(0.5)
    check(not children_of(SERVER.pid), "script toujours vivant après le départ du client")


# --------------------------------------------------------------------------
# Keep-alive et timeouts
# --------------------------------------------------------------------------

@test("keep-alive")
def deux_requetes_meme_connexion():
    conn = Conn()
    try:
        conn.send(build("GET", "/"))
        r1 = conn.read_response()
        conn.send(build("GET", "/files/hello.txt"))
        r2 = conn.read_response()
        expect_status(r1, 200)
        expect_status(r2, 200)
        check(r2.body == b"HELLO-FILE\n", "deuxième réponse incorrecte")
        check((r1.header("connection") or "keep-alive").lower() == "keep-alive", "Connection: keep-alive attendu")
    finally:
        conn.close()


@test("keep-alive")
def pipelining():
    conn = Conn()
    try:
        conn.send(build("GET", "/files/hello.txt") * 3 + build("GET", "/style.css"))
        bodies = [conn.read_response().body for _ in range(4)]
        check(bodies[:3] == [b"HELLO-FILE\n"] * 3, "réponses pipelinées incorrectes")
        check(b"color" in bodies[3], "quatrième réponse pipelinée incorrecte")
    finally:
        conn.close()


@test("keep-alive")
def connection_close_respecte():
    conn = Conn()
    try:
        conn.send(build("GET", "/", {"Connection": "close"}))
        r = conn.read_response()
        check((r.header("connection") or "").lower() == "close", "Connection: close attendu")
        check(conn.is_closed(), "la connexion reste ouverte")
    finally:
        conn.close()


@test("keep-alive")
def http10_ferme_par_defaut():
    conn = Conn()
    try:
        conn.send(b"GET / HTTP/1.0\r\n\r\n")
        expect_status(conn.read_response(), 200)
        check(conn.is_closed(), "HTTP/1.0 sans keep-alive doit fermer")
    finally:
        conn.close()


@test("keep-alive")
def client_lent_ne_bloque_pas_les_autres():
    idle = [Conn() for _ in range(20)]
    try:
        for c in idle:
            c.send(b"GET / HTTP/1.1\r\n")  # en-têtes jamais terminés
        start = time.monotonic()
        still_alive()
        check(time.monotonic() - start < 1, "les clients lents ralentissent le serveur")
    finally:
        for c in idle:
            c.close()


@test("keep-alive")
def connexions_simultanees():
    errors = []

    def worker():
        try:
            for _ in range(10):
                if get("/files/hello.txt").body != b"HELLO-FILE\n":
                    errors.append("corps")
        except Exception as e:  # noqa: BLE001
            errors.append(repr(e))

    threads = [threading.Thread(target=worker) for _ in range(30)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    check(not errors, f"{len(errors)} échec(s) : {errors[:3]}")


@test("keep-alive", slow=True)
def timeout_en_tetes_408():
    conn = Conn(timeout=20)
    try:
        conn.send(b"GET / HTTP/1.1\r\nHost: x\r\n")
        start = time.monotonic()
        r = conn.read_response()
        expect_status(r, 408)
        check(time.monotonic() - start < 15, "408 trop tardive")
        check(conn.is_closed(), "connexion non fermée après la 408")
    finally:
        conn.close()


@test("keep-alive", slow=True)
def timeout_keep_alive_inactif():
    conn = Conn(timeout=20)
    try:
        conn.send(build("GET", "/"))
        conn.read_response()
        check(conn.is_closed(wait=15), "connexion keep-alive inactive jamais fermée")
    finally:
        conn.close()


# --------------------------------------------------------------------------
# Configurations invalides (lancent leur propre serveur)
# --------------------------------------------------------------------------

def server_block(ports):
    """Bloc server minimal (une directive par ligne, comme l'exige le parseur)."""
    return (f"server {{\n    ports {ports}\n    route / {{\n"
            "        root ./tests/www\n        index index.html\n    }\n}\n")


def run_config(path, wait=1.0):
    """Lance le binaire sur une config ; renvoie (code ou None si vivant, sortie, process)."""
    proc = subprocess.Popen([str(BINARY), str(path)], cwd=ROOT,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        out, _ = proc.communicate(timeout=wait)
        return proc.returncode, out.decode("utf-8", "replace"), None
    except subprocess.TimeoutExpired:
        return None, "", proc


@test("configs invalides")
def fichier_absent():
    code, out, _ = run_config("config/nexiste_pas.conf")
    check(code not in (None, 0), "code de sortie 0 pour un fichier absent")
    check(out.strip(), "aucun message d'erreur")


@test("configs invalides")
def erreurs_fatales():
    for name in ("missing_brace", "bad_port", "duplicate_port", "unknown_directive"):
        code, out, proc = run_config(f"config/invalid/{name}.conf")
        if proc:
            proc.kill()
            proc.wait()
        check(code not in (None, 0), f"{name}.conf : le serveur démarre ou sort avec 0")
        check(re.search(r":\d+", out), f"{name}.conf : message sans numéro de ligne : {out!r}")


@test("configs invalides")
def bloc_invalide_ignore_les_autres_servent():
    conf = TMP / "partial.conf"
    conf.write_text(
        server_block("18090")       # valide
        + server_block("18091 abc")  # port invalide
        + server_block("18092 18090")  # conflit avec le premier bloc
        + server_block("18093 18093")  # port répété dans le même bloc
    )
    proc = subprocess.Popen([str(BINARY), str(conf)], cwd=ROOT,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        check(wait_port(18090), "le serveur valide n'a pas démarré")
        check(b"ALPHA-INDEX" in get("/", port=18090).body, "le serveur valide ne répond pas")
        for port in (18091, 18092, 18093):
            check(not port_open(port), f"le port {port} d'un bloc invalide est ouvert")
    finally:
        proc.send_signal(signal.SIGINT)
        try:
            out, _ = proc.communicate(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
            out, _ = proc.communicate()
    text = out.decode("utf-8", "replace")
    check(text.count("ignoré") >= 3, f"messages d'erreur attendus pour les 3 blocs :\n{text}")


@test("configs invalides")
def port_deja_occupe():
    blocker = socket.socket()
    blocker.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    blocker.bind((HOST, 18095))
    blocker.listen()
    conf = TMP / "busy.conf"
    conf.write_text(server_block("18095 18096"))
    proc = subprocess.Popen([str(BINARY), str(conf)], cwd=ROOT,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        check(wait_port(18096), "le port libre n'est pas servi quand l'autre est occupé")
        expect_status(get("/", port=18096), 200)
    finally:
        proc.kill()
        proc.wait()
        blocker.close()


# --------------------------------------------------------------------------
# Utilitaires processus
# --------------------------------------------------------------------------

def port_open(port):
    try:
        socket.create_connection((HOST, port), timeout=0.3).close()
        return True
    except OSError:
        return False


def wait_port(port, timeout=5.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if port_open(port):
            return True
        time.sleep(0.05)
    return False


def children_of(pid):
    try:
        text = Path(f"/proc/{pid}/task/{pid}/children").read_text()
    except OSError:
        return []
    return [int(p) for p in text.split()]


def proc_state(pid):
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
        return stat.rsplit(")", 1)[1].split()[0]
    except OSError:
        return "?"


def fd_count(pid):
    try:
        return len(os.listdir(f"/proc/{pid}/fd"))
    except OSError:
        return -1


SERVER = None


def main():
    global SERVER
    os.chdir(ROOT)
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    fast = "--fast" in sys.argv

    if not BINARY.exists():
        print("Compilation (cargo build --release)…")
        subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=ROOT, check=True)

    shutil.rmtree(TMP, ignore_errors=True)
    UPLOADS.mkdir(parents=True)

    if port_open(PORT) or port_open(PORT2):
        print(f"{RED}Les ports {PORT}/{PORT2} sont déjà utilisés.{RESET}")
        return 1

    log = open(TMP / "server.log", "wb")
    SERVER = subprocess.Popen([str(BINARY), CONFIG], cwd=ROOT, stdout=log, stderr=subprocess.STDOUT)
    if not (wait_port(PORT) and wait_port(PORT2)):
        print(f"{RED}Le serveur n'a pas démarré, voir {TMP / 'server.log'}{RESET}")
        SERVER.kill()
        return 1

    selected = [t for t in TESTS
                if (not args or t[0] in args or t[1] in args) and not (fast and t[3])]
    time.sleep(0.3)  # laisse le serveur fermer les connexions de wait_port
    fds_before = fd_count(SERVER.pid)

    # Les tests lents (attente de timeouts) tournent en parallèle des autres.
    results = {}

    def run(test_entry):
        category, name, fn, _ = test_entry
        start = time.monotonic()
        try:
            fn()
            results[name] = (True, "", time.monotonic() - start)
        except Fail as e:
            results[name] = (False, str(e), time.monotonic() - start)
        except Exception as e:  # noqa: BLE001
            results[name] = (False, f"{type(e).__name__}: {e}", time.monotonic() - start)

    slow = [t for t in selected if t[3]]
    threads = []
    # Les deux tests CGI lents comptent les processus fils : on les enchaîne.
    cgi_slow = [t for t in slow if t[0] == "cgi"]
    other_slow = [t for t in slow if t[0] != "cgi"]
    for group in ([cgi_slow] if cgi_slow else []) + [[t] for t in other_slow]:
        th = threading.Thread(target=lambda g=group: [run(t) for t in g])
        th.start()
        threads.append(th)
    for t in selected:
        if not t[3]:
            if t[1] == "cgi_pas_de_zombie" and cgi_slow:
                continue  # incompatible avec un loop.py en cours ; lancé après
            run(t)
    for th in threads:
        th.join()
    zombie_test = [t for t in selected if t[1] == "cgi_pas_de_zombie"]
    if zombie_test and cgi_slow:
        run(zombie_test[0])

    # Plus aucune connexion de test ouverte : les fd doivent être revenus au niveau initial.
    time.sleep(0.5)
    fds_after = fd_count(SERVER.pid)
    alive = SERVER.poll() is None

    SERVER.send_signal(signal.SIGINT)
    try:
        SERVER.wait(timeout=3)
    except subprocess.TimeoutExpired:
        SERVER.kill()
        SERVER.wait()
    log.close()

    passed = failed = 0
    current = None
    for category, name, _, _ in selected:
        if category != current:
            current = category
            print(f"\n{category}")
        ok, msg, duration = results.get(name, (False, "non exécuté", 0))
        tag = f"{GREEN}PASS{RESET}" if ok else f"{RED}FAIL{RESET}"
        extra = f" {DIM}({duration:.1f} s){RESET}" if duration >= 1 else ""
        print(f"  {tag} {name}{extra}" + ("" if ok else f"\n       {RED}{msg}{RESET}"))
        passed += ok
        failed += not ok

    print()
    print(f"Serveur toujours vivant à la fin : {'oui' if alive else RED + 'NON' + RESET}")
    leak = fds_after > fds_before
    print(f"Descripteurs ouverts : {fds_before} avant, {fds_after} après"
          + (f" {RED}(fuite ?){RESET}" if leak else ""))
    total = f"{passed}/{passed + failed} tests réussis"
    print(f"{GREEN if not failed else RED}{total}{RESET}  {DIM}(journal : tests/tmp/server.log){RESET}")
    return 0 if failed == 0 and alive and not leak else 1


if __name__ == "__main__":
    sys.exit(main())
