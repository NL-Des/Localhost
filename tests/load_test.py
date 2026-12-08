#!/usr/bin/env python3
"""Test de charge façon `siege -b`, avec surveillance des fuites.

Des clients en parallèle envoient des requêtes en boucle pendant une durée
donnée, sans pause. Chaque seconde, le script relève le nombre de descripteurs
ouverts et la mémoire (RSS) du serveur. À la fin : disponibilité, débit,
évolution des fd et de la RSS, connexions restées en CLOSE_WAIT.

    python3 tests/load_test.py                  # lance son propre serveur (tests/test.conf)
    python3 tests/load_test.py --pid 1234 --port 8080   # serveur déjà lancé
    python3 tests/load_test.py -c 100 -t 60 --path /cgi-bin/hello.py

Si `siege` est installé, l'équivalent est :
    siege -b -t30S http://127.0.0.1:18080/
"""

import argparse
import os
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BINARY = ROOT / "target" / "release" / "localhost"
HOST = "127.0.0.1"


def fd_count(pid):
    try:
        return len(os.listdir(f"/proc/{pid}/fd"))
    except OSError:
        return -1


def rss_kib(pid):
    try:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith("VmRSS:"):
                return int(line.split()[1])
    except OSError:
        pass
    return -1


def close_wait(port):
    try:
        out = subprocess.run(["ss", "-tan", "state", "close-wait", f"( sport = :{port} )"],
                             capture_output=True, text=True, check=False).stdout
    except FileNotFoundError:
        return None
    return max(0, len(out.strip().splitlines()) - 1)


def read_response(sock, buf):
    """Lit une réponse complète (Content-Length). Renvoie (statut, reste du tampon)."""
    while b"\r\n\r\n" not in buf:
        chunk = sock.recv(65536)
        if not chunk:
            raise ConnectionError("fermée")
        buf += chunk
    head, buf = buf.split(b"\r\n\r\n", 1)
    status = int(head[9:12])
    length = 0
    for line in head.split(b"\r\n")[1:]:
        name, _, value = line.partition(b":")
        if name.strip().lower() == b"content-length":
            length = int(value.strip())
    while len(buf) < length:
        chunk = sock.recv(65536)
        if not chunk:
            raise ConnectionError("corps incomplet")
        buf += chunk
    return status, buf[length:]


class Stats:
    def __init__(self):
        self.lock = threading.Lock()
        self.ok = 0
        self.failed = 0
        self.errors = {}

    def add(self, ok, reason=None):
        with self.lock:
            if ok:
                self.ok += 1
            else:
                self.failed += 1
                self.errors[reason] = self.errors.get(reason, 0) + 1


def worker(port, path, keep_alive, deadline, stats):
    request = (f"GET {path} HTTP/1.1\r\nHost: localhost\r\n"
               f"Connection: {'keep-alive' if keep_alive else 'close'}\r\n\r\n").encode()
    sock, buf = None, b""
    while time.monotonic() < deadline:
        try:
            if sock is None:
                sock = socket.create_connection((HOST, port), timeout=10)
                buf = b""
            sock.sendall(request)
            status, buf = read_response(sock, buf)
            stats.add(200 <= status < 400, f"HTTP {status}")
            if not keep_alive:
                sock.close()
                sock = None
        except Exception as e:  # noqa: BLE001
            # Comme siege : une connexion keep-alive fermée par le serveur entre
            # deux requêtes n'est pas une erreur, on se reconnecte.
            if sock is not None and keep_alive and isinstance(e, ConnectionError) and buf == b"":
                pass
            else:
                stats.add(False, type(e).__name__)
            if sock is not None:
                sock.close()
            sock = None
    if sock is not None:
        sock.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("-c", "--clients", type=int, default=50, help="clients simultanés (défaut 50)")
    parser.add_argument("-t", "--time", type=int, default=30, help="durée en secondes (défaut 30)")
    parser.add_argument("--port", type=int, default=18080)
    parser.add_argument("--path", default="/files/hello.txt", help="URL demandée")
    parser.add_argument("--close", action="store_true", help="une connexion par requête (sans keep-alive)")
    parser.add_argument("--pid", type=int, help="PID d'un serveur déjà lancé")
    args = parser.parse_args()

    server = None
    pid = args.pid
    if pid is None:
        if not BINARY.exists():
            subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=ROOT, check=True)
        server = subprocess.Popen([str(BINARY), "tests/test.conf"], cwd=ROOT,
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        pid = server.pid
        for _ in range(100):
            try:
                socket.create_connection((HOST, args.port), timeout=0.2).close()
                break
            except OSError:
                time.sleep(0.05)
        time.sleep(0.3)

    mode = "une connexion par requête" if args.close else "keep-alive"
    print(f"{args.clients} clients, {args.time} s, GET {args.path} sur le port {args.port} ({mode}), PID {pid}")
    fds_start, rss_start = fd_count(pid), rss_kib(pid)

    stats = Stats()
    deadline = time.monotonic() + args.time
    threads = [threading.Thread(target=worker, args=(args.port, args.path, not args.close, deadline, stats))
               for _ in range(args.clients)]
    start = time.monotonic()
    for t in threads:
        t.start()

    samples = []
    while any(t.is_alive() for t in threads):
        time.sleep(1)
        fds, rss = fd_count(pid), rss_kib(pid)
        samples.append((fds, rss))
        elapsed = time.monotonic() - start
        print(f"\r  {elapsed:5.1f} s  requêtes {stats.ok + stats.failed:7d}  "
              f"échecs {stats.failed:5d}  fd {fds:4d}  RSS {rss / 1024:6.1f} Mo", end="", flush=True)
    for t in threads:
        t.join()
    duration = time.monotonic() - start
    print()

    time.sleep(1.5)  # laisse le serveur fermer les dernières connexions
    fds_end, rss_end = fd_count(pid), rss_kib(pid)
    alive = (server.poll() is None) if server else Path(f"/proc/{pid}").exists()
    cw = close_wait(args.port)

    total = stats.ok + stats.failed
    availability = 100.0 * stats.ok / total if total else 0.0
    print()
    print(f"Transactions        : {stats.ok} réussies, {stats.failed} échouées")
    print(f"Disponibilité       : {availability:.2f} %  (objectif ≥ 99,5 %)")
    print(f"Débit               : {total / duration:.0f} requêtes/s")
    if stats.errors:
        print(f"Erreurs             : {stats.errors}")
    print(f"Descripteurs        : {fds_start} au début, max {max(s[0] for s in samples)} en charge, {fds_end} à la fin")
    print(f"Mémoire (RSS)       : {rss_start / 1024:.1f} Mo au début, max {max(s[1] for s in samples) / 1024:.1f} Mo, "
          f"{rss_end / 1024:.1f} Mo à la fin")
    if cw is not None:
        print(f"CLOSE_WAIT restants : {cw}")
    print(f"Serveur vivant      : {'oui' if alive else 'NON'}")

    if server:
        server.terminate()
        server.wait()

    ok = alive and availability >= 99.5 and fds_end <= fds_start and (cw or 0) == 0
    print("RÉSULTAT            :", "OK" if ok else "ÉCHEC")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
