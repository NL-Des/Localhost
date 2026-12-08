#!/bin/sh
# Second interpréteur (bonus) : un script shell.
printf 'Content-Type: text/plain; charset=utf-8\r\n\r\n'
printf 'Bonjour depuis /bin/sh !\n'
printf 'REQUEST_METHOD=%s\nQUERY_STRING=%s\n' "$REQUEST_METHOD" "$QUERY_STRING"
