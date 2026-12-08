#!/usr/bin/env python3
"""En-têtes CGI : Status, Set-Cookie, et redirection avec ?go=1."""
import os

if "go=1" in os.environ.get("QUERY_STRING", ""):
    print("Location: /cgi-bin/hello.py?name=redirige")
    print()
else:
    print("Status: 418 I'm a teapot")
    print("Content-Type: text/plain; charset=utf-8")
    print("Set-Cookie: cgi=1; Path=/")
    print()
    print("Statut et en-têtes choisis par le script.")
