#!/usr/bin/env python3
"""Affiche les variables d'environnement CGI reçues (texte brut)."""
import os

print("Content-Type: text/plain; charset=utf-8")
print()
for key in sorted(os.environ):
    print(f"{key}={os.environ[key]}")
