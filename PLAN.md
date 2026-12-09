# PLAN — Parcours de lecture et de commentaire du projet Localhost

## Contexte
Tu veux commenter à la main tout `src/` (~5 900 lignes, 90 fichiers) pour apprendre. Ce fichier donne l'**ordre de lecture**.
Principe retenu : **des fondations vers le haut** (un fichier ne dépend que de ce que tu as déjà commenté), puis on suit **le trajet d'une requête** (socket → parsing → routage → handler → réponse). Les `tests.rs` d'un module viennent juste après lui : ils montrent le comportement attendu, et c'est la meilleure vérification de ta compréhension.

Le README ("Ordre conseillé", l. 321) donne l'ordre de *construction* ; ici c'est l'ordre de *lecture*, plus fin, mais il suit la même logique.

## Schéma du parcours

```mermaid
flowchart TD
    E0["0. Vue d'ensemble<br/>README · default.conf · main.rs"]
    E1["1. Briques de base<br/>error.rs · log.rs · net/"]
    E2["2. Vocabulaire HTTP<br/>status · mime · request/ · response/<br/>chunked/ · multipart/"]
    E3["3. Configuration<br/>config/lexer · config/mod · config/parser/"]
    E4["4. Sessions<br/>session/"]
    E5["5. Handlers<br/>handlers/ · handlers/upload/"]
    E6["6. Routage<br/>http/router/"]
    E7["7. CGI<br/>cgi/ · cgi/process/ · cgi/output/"]
    E8["8. Connexion client<br/>server/connection/"]
    E9["9. Boucle epoll<br/>server/event_loop/ · retour main.rs"]
    E10["10. Tests bout en bout<br/>tests/*.py"]

    E0 --> E1 --> E2 --> E3 --> E4 --> E5 --> E6 --> E7 --> E8 --> E9 --> E10

    E1 -. "sockets, epoll" .-> E9
    E2 -. "Request / Response" .-> E5
    E3 -. "ServerConfig, Route" .-> E6
    E4 -. "Sessions" .-> E6
    E5 -. "handlers" .-> E6
    E6 -. "router" .-> E8
    E7 -. "CgiProcess" .-> E9
```

Flèches pleines = ordre de lecture. Pointillés = « ce module est utilisé par ».

Trajet d'une requête, à garder en tête pendant les étapes 8–9 :

```mermaid
sequenceDiagram
    participant C as Client
    participant EL as event_loop
    participant CO as connection
    participant RQ as http/request
    participant RT as http/router
    participant H as handlers / cgi
    participant RS as http/response
    C->>EL: connexion (accept)
    EL->>CO: nouvelle Connection
    C->>CO: octets (epoll IN)
    CO->>RQ: parse_head + corps (chunked/multipart)
    CO->>RT: select_server / select_route
    RT->>H: fichier, autoindex, upload, delete, session ou CGI
    H-->>RS: Response
    RS-->>CO: sérialisation
    CO-->>C: écriture (epoll OUT)
```

## Étape 0 — Vue d'ensemble (sans commenter)
`README.md` (sections Principe, HTTP, Architecture) → `config/default.conf` → `src/main.rs` (déjà commencé).

## Étape 1 — Briques de base
1. `src/error.rs`, `src/log.rs`
2. `src/net/mod.rs` (signaux, `ignore_sigpipe`, `OwnedFd`) → `src/net/socket.rs` → `src/net/epoll.rs`
   *Ici tu rencontres le `unsafe`/libc : prends le temps, c'est le cœur technique.*

## Étape 2 — Le vocabulaire HTTP (pur, sans réseau)
3. `src/http/status.rs`, `src/http/mime.rs`, `src/http/mod.rs` (helper `find`)
4. Requête : `request/method.rs` → `request/uri.rs` → `request/parse.rs` → `request/body.rs` → `request/mod.rs` → `request/tests/{mod,uri}.rs`
5. Réponse : `response/date.rs` → `response/file.rs` → `response/serialize.rs` → `response/mod.rs` → `response/tests.rs`
6. Corps spéciaux : `chunked/feed.rs` → `chunked/mod.rs` → `chunked/tests.rs` ; `multipart/headers.rs` → `multipart/mod.rs` → `multipart/tests.rs`

## Étape 3 — Configuration
7. `src/config/lexer.rs` → `src/config/mod.rs` (structs `ServerConfig`, `Route`)
8. `config/parser/` : `mod.rs` → `tree.rs` → `args.rs` → `values.rs` → `listen.rs` → `error_pages.rs` → `route.rs` → `server.rs` → `tests/{mod,values,errors}.rs` (+ `config/invalid/` en parallèle)

## Étape 4 — Sessions
9. `src/session/cookie.rs` → `src/session/mod.rs` → `src/session/tests.rs`

## Étape 5 — Ce que le serveur sert (handlers)
10. `handlers/mod.rs` → `error_page.rs` → `static_file.rs` → `autoindex.rs` → `delete.rs` → `session.rs`
11. `handlers/upload/` : `save.rs` → `reply.rs` → `mod.rs` → `tests.rs`

## Étape 6 — Routage (relie HTTP + config + handlers)
12. `http/router/select.rs` → `reply.rs` → `mod.rs` → `tests.rs`

## Étape 7 — CGI
13. `cgi/script.rs` → `cgi/env.rs` → `cgi/mod.rs` → `cgi/child.rs` → `cgi/spawn.rs` (fork/execve/pipes)
14. `cgi/process/{mod,io,wait}.rs` → `cgi/output/{head,mod,tests}.rs` → `cgi/tests.rs`
    *À lire avec les scripts de `cgi-bin/` sous les yeux.*

## Étape 8 — Le serveur : connexion d'un client
15. `server/connection/state.rs` (machine à états) → `io.rs` → `advance.rs` → `reply.rs` → `timeout.rs` → `mod.rs`

## Étape 9 — Le chef d'orchestre : la boucle epoll
16. `server/timeout.rs`, `server/cgi_table.rs`, `server/mod.rs`
17. `server/event_loop/listeners.rs` → `accept.rs` → `cgi.rs` → `lifecycle.rs` → `mod.rs` (`run()`)
18. Retour à `src/main.rs` : relis tes commentaires du début, tu verras le chemin complet.

## Étape 10 — Bout en bout
`tests/test_server.py`, `tests/load_test.py`, `tests/test.conf` (à lire, pas forcément commenter).

## Méthode conseillée par fichier
- Lire le fichier + son `tests.rs` avant d'écrire un seul commentaire.
- Commenter le *pourquoi* (ex. pourquoi non bloquant, pourquoi `OwnedFd`), pas le *quoi*.
- Une étape = un commit (`docs: commentaires étape N`) sur une branche `docs/commentaires`, pour garder `main` propre.
- Vérifier à chaque étape : `cargo build && cargo clippy && cargo test` (les commentaires ne cassent rien, mais un `//` mal placé peut).
