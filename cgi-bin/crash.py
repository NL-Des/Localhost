#!/usr/bin/env python3
"""Script qui plante : code de sortie ≠ 0, le serveur doit répondre 500."""
print("Content-Type: text/plain")
print()
raise RuntimeError("plantage volontaire")
