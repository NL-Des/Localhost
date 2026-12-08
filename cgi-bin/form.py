#!/usr/bin/env python3
"""Formulaire : GET affiche le formulaire, POST lit le corps sur stdin et le réaffiche.

Le serveur décode lui-même un corps chunked : le script reçoit toujours un
corps brut, de longueur CONTENT_LENGTH, terminé par EOF.
"""
import html
import os
import sys
from urllib.parse import parse_qs

method = os.environ.get("REQUEST_METHOD", "GET")
body = sys.stdin.buffer.read() if method == "POST" else b""

print("Content-Type: text/html; charset=utf-8")
print()
print("""<!DOCTYPE html>
<html lang="fr">
<head><meta charset="utf-8"><title>CGI form</title></head>
<body>
  <h1>Formulaire CGI</h1>
  <form method="post">
    <p><label>Nom <input name="nom"></label></p>
    <p><label>Message <textarea name="message"></textarea></label></p>
    <p><button>Envoyer</button></p>
  </form>""")

if method == "POST":
    content_type = os.environ.get("CONTENT_TYPE", "")
    print(f"  <h2>Reçu : {len(body)} octet(s)</h2>")
    print(f"  <p>CONTENT_LENGTH = {html.escape(os.environ.get('CONTENT_LENGTH', '(absent)'))}, "
          f"CONTENT_TYPE = {html.escape(content_type)}</p>")
    if content_type.startswith("application/x-www-form-urlencoded"):
        fields = parse_qs(body.decode("utf-8", "replace"), keep_blank_values=True)
        print("  <ul>")
        for key, values in fields.items():
            for value in values:
                print(f"    <li><b>{html.escape(key)}</b> = {html.escape(value)}</li>")
        print("  </ul>")
    print(f"  <pre>{html.escape(body.decode('utf-8', 'replace'))}</pre>")

print("</body>\n</html>")
