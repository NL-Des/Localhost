#!/usr/bin/env python3
"""GET simple : affiche un message et la query string décodée."""
import html
import os
from urllib.parse import parse_qs

params = parse_qs(os.environ.get("QUERY_STRING", ""))
name = params.get("name", ["inconnu"])[0]

print("Content-Type: text/html; charset=utf-8")
print()
print(f"""<!DOCTYPE html>
<html lang="fr">
<head><meta charset="utf-8"><title>CGI hello</title></head>
<body>
  <h1>Bonjour, {html.escape(name)} !</h1>
  <p>Méthode : {html.escape(os.environ.get("REQUEST_METHOD", ""))}</p>
  <p>Query string : <code>{html.escape(os.environ.get("QUERY_STRING", ""))}</code></p>
  <p>Essayez <a href="?name=Ada">?name=Ada</a>.</p>
</body>
</html>""")
