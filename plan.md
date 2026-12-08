# Plan de réalisation — Localhost (serveur HTTP en Rust)

Objectif : un serveur HTTP/1.1 mono-thread, non bloquant (epoll), configurable comme NGINX, qui ne plante jamais et tient ≥ 99,5 % de disponibilité sous `siege -b`.

Dépendance unique : `libc`. Pas de tokio, hyper, nix, mio, etc.

---

## 0. Préparation (½ jour)

- [ ] `cargo init --name localhost` ; ajouter `libc = "0.2"` dans `Cargo.toml`.
- [ ] Lints dans `main.rs` : `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]` (hors tests).
- [ ] Arborescence :

```
src/
├── main.rs            // args, chargement config, signal(SIGPIPE, SIG_IGN), lancement boucle
├── error.rs           // type d'erreur commun
├── config/
│   ├── mod.rs         // structs Config, ServerConfig, Route
│   ├── lexer.rs       // tokens : mots, `{`, `}`, fin de ligne
│   └── parser.rs      // tokens -> Config + validation
├── net/
│   ├── socket.rs      // wrappers sûrs : socket/bind/listen/accept/recv/send/close, O_NONBLOCK
│   └── epoll.rs       // struct Epoll { fd } : add/modify/delete/wait, Drop -> close
├── server/
│   ├── event_loop.rs  // boucle principale, dispatch des événements
│   ├── connection.rs  // struct Connection + machine à états
│   └── timeout.rs     // balayage des connexions inactives
├── http/
│   ├── request.rs     // parseur incrémental (ligne, en-têtes, corps)
│   ├── chunked.rs     // décodeur Transfer-Encoding: chunked
│   ├── multipart.rs   // découpage multipart/form-data
│   ├── response.rs    // builder, sérialisation, reason phrases
│   ├── status.rs      // codes de statut
│   ├── mime.rs        // extension -> Content-Type
│   └── router.rs      // choix vhost + route, méthodes, redirections
├── handlers/
│   ├── static_file.rs // GET fichier / index
│   ├── autoindex.rs   // listing HTML de dossier
│   ├── upload.rs      // POST (brut + multipart)
│   ├── delete.rs      // DELETE
│   └── error_page.rs  // pages par défaut + custom
├── cgi/
│   ├── mod.rs         // lancement fork/execve, env CGI
│   └── process.rs     // état d'un CGI en cours (pipes, pid, tampons, timeout)
└── session.rs         // cookies, table session_id -> données
www/                   // site de démo (index, erreurs, uploads, cgi-bin)
config/                // default.conf + configs invalides pour les tests
tests/                 // suite de tests (bash/python + curl)
```

**Règle `unsafe`** : tous les appels `libc` vivent dans `net/` et `cgi/`, dans des fonctions courtes qui retournent `io::Result<T>` (via `std::io::Error::last_os_error()`). Le reste du code n'a aucun `unsafe`.

---

## Étape 1 — Serveur bloquant « Hello » (½ jour)

But : comprendre les sockets.

- [ ] `socket(AF_INET, SOCK_STREAM)`, `setsockopt(SO_REUSEADDR)`, `bind`, `listen`, `accept`, `read`, `write`, `close`.
- [ ] Répondre `HTTP/1.1 200 OK` + `Content-Length` + « Hello ».
- Test : `curl -v http://127.0.0.1:8080/`.

Cette version sera remplacée par l'étape 2 ; ne pas la peaufiner.

---

## Étape 2 — Boucle epoll non bloquante (1–2 jours)

C'est le cœur noté par l'audit (questions 1 à 8).

- [ ] `net/epoll.rs` : `epoll_create1(EPOLL_CLOEXEC)`, `epoll_ctl(ADD/MOD/DEL)`, `epoll_wait(timeout = 1000 ms)`.
- [ ] Sockets d'écoute et clients en `O_NONBLOCK` (`fcntl` ou `accept4(SOCK_NONBLOCK | SOCK_CLOEXEC)`).
- [ ] `HashMap<RawFd, Connection>` + `HashMap<RawFd, ListenerInfo>` + `HashMap<RawFd, CgiFdOwner>` (fd de pipe -> fd client).
- [ ] Dispatch :
  - fd d'écoute lisible → **un** `accept4`, enregistrer le client en `EPOLLIN | EPOLLRDHUP`.
  - client `EPOLLIN` → **un** `recv` dans le tampon, puis faire avancer le parseur.
  - client `EPOLLOUT` → **un** `send` d'un morceau de la réponse.
  - `EPOLLERR | EPOLLHUP` ou `recv` = 0 ou erreur ≠ EAGAIN → fermer.
- [ ] Interest dynamique : `EPOLLIN` pendant la lecture, `EPOLLOUT` seulement quand une réponse est prête (évite la boucle chaude).
- [ ] `close_connection(fd)` unique : `epoll_ctl(DEL)`, `close`, retrait des maps, nettoyage du CGI associé. **Toujours passer par elle.**
- [ ] `signal(SIGPIPE, SIG_IGN)` au démarrage + `MSG_NOSIGNAL` sur `send`.
- [ ] Vérifier toutes les valeurs de retour (`-1` → `errno`) ; `EAGAIN`/`EWOULDBLOCK`/`EINTR` ne sont pas des erreurs.

Machine à états d'une connexion :

```
ReadingHeaders -> ReadingBody -> Processing -> (WaitingCgi) -> Writing -> keep-alive ? ReadingHeaders : Closed
```

Test : plusieurs `curl` en parallèle, `nc 127.0.0.1 8080` laissé ouvert sans bloquer les autres.

---

## Étape 3 — HTTP : parsing, fichiers statiques, erreurs (2–3 jours)

### Parseur incrémental (`http/request.rs`)
- [ ] Chercher `\r\n\r\n` dans le tampon ; limite de taille des en-têtes (ex. 8 Ko → 431 ou 400).
- [ ] Ligne de requête : méthode, cible, version (`HTTP/1.1` ou `HTTP/1.0`, sinon 505/400).
- [ ] En-têtes : noms insensibles à la casse, valeurs trimées ; `Host` obligatoire en 1.1 (sinon 400).
- [ ] Cible : séparer chemin et `?query`, décoder les `%XX`, normaliser (`.`, `..`, `//`). Un `..` qui sort de la racine → 403.
- [ ] Corps : `Content-Length` (lecture jusqu'à N octets) ou `Transfer-Encoding: chunked` (étape 5). Les deux en même temps → 400.
- [ ] Méthode inconnue → 501 ; méthode connue mais non autorisée → 405 + en-tête `Allow`.
- [ ] Gérer le pipelining : les octets après le corps restent dans le tampon pour la requête suivante.

### Réponses (`http/response.rs`)
- [ ] Builder : statut, en-têtes, corps → `Vec<u8>` ; envoyer avec un offset (écriture partielle possible).
- [ ] Toujours `Content-Length`, `Date`, `Server`, `Connection: keep-alive|close`.
- [ ] Gros fichiers : lire par blocs (ex. 64 Ko) entre deux `EPOLLOUT` plutôt que tout charger en mémoire (optionnel mais conseillé).

### Handlers
- [ ] Fichier statique + `mime.rs` (html, css, js, png, jpg, gif, svg, ico, txt, json, pdf, mp4…, défaut `application/octet-stream`).
- [ ] Dossier : fichier `index` s'il existe, sinon autoindex si activé, sinon 403. URL de dossier sans `/` final → 301 vers `chemin/`.
- [ ] Pages d'erreur par défaut générées en mémoire : 400, 403, 404, 405, 413, 500 (+ 501, 505, 408, 431).
- [ ] Keep-alive : HTTP/1.1 par défaut, `Connection: close` respecté ; fermer après les erreurs de parsing.

Tests : `curl -v` sur fichier, dossier, fichier absent, `/../../etc/passwd`, `curl --path-as-is`, comparaison avec NGINX.

---

## Étape 4 — Fichier de configuration (2 jours)

### Syntaxe (celle du README)
```
server {
    host 127.0.0.1
    ports 8080 8081
    server_name monsite.local
    error_page 404 ./www/errors/404.html
    client_body_size 10M
    route / { root ./www  methods GET  index index.html  autoindex off }
    route /upload { root ./www/uploads  methods GET POST DELETE }
    route /ancien { redirect /nouveau }
    route /cgi-bin { root ./cgi  cgi .py /usr/bin/python3 }
}
```

### Implémentation
- [ ] Lexer (mots, `{`, `}`, retours ligne) → parser récursif → `Vec<ServerConfig>`.
- [ ] Erreurs avec numéro de ligne : `config:12: directive inconnue 'rooot'`. Jamais de panic.
- [ ] Deux niveaux d'erreur (audit Q31 : une config invalide ne doit pas faire tomber les autres serveurs) :
  - **Erreur de syntaxe** (fichier absent/illisible, accolade manquante, token inattendu) → message + sortie avec code ≠ 0.
  - **Erreur de validation dans un bloc `server`** (port invalide, conflit, route invalide, directive inconnue) → message `config:12: server #2 ignoré : ...`, on écarte ce bloc et on démarre les autres.
  - S'il ne reste aucun serveur valide → sortie avec code ≠ 0.
- [ ] Valeurs par défaut : methods = GET, autoindex off, client_body_size = 1M, index absent.
- [ ] Tailles `K`/`M`/`G` ; redirect avec code optionnel (`redirect 301 /nouveau`).
- [ ] Validation :
  - port hors 1–65535, directive dupliquée, route sans root ni redirect → erreur claire.
  - Conflits de ports (audit Q30, « dans le même serveur ou entre serveurs différents ») → erreur détectée et signalée :
    - même port répété dans un même serveur ;
    - deux serveurs sur le même `host:port` avec le même `server_name` ;
    - deux serveurs sur le même `host:port` **sans** `server_name`.
    Le bloc en double est rejeté et le message indique lequel est ignoré.
  - Même `host:port` avec des `server_name` **différents** → autorisé (virtual hosts, nécessaires pour Q11).
- [ ] Un listener par couple `host:port` unique ; plusieurs `ServerConfig` peuvent y être rattachés (virtual hosts).
- [ ] Si un `bind` échoue (port occupé), journaliser et continuer avec les autres listeners ; quitter seulement s'il n'en reste aucun (audit Q31).
- [ ] Chemin de config en argument : `./localhost config/default.conf` (défaut si absent).

### Routage (`http/router.rs`)
- [ ] Choix du serveur : listener → serveurs rattachés → `Host` (sans le port) == `server_name`, sinon le premier.
- [ ] Choix de la route : plus long préfixe qui correspond **sur une frontière de segment** (`/up` ne doit pas capter `/upload`).
- [ ] Mapping : `root` + (chemin − préfixe de route). Ex. `/test/page.html`, route `/test`, root `/usr/Desktop` → `/usr/Desktop/page.html`.
- [ ] Ordre : redirect → méthode autorisée (405) → taille du corps (413) → CGI ? → handler statique/upload/delete.
- [ ] Pages d'erreur custom : lire le fichier de `error_page` ; s'il manque, retomber sur la page par défaut.

Tests : `curl --resolve test.com:8080:127.0.0.1 http://test.com:8080/`, `curl -H "Host: autre.local"`, deux ports, configs invalides.

---

## Étape 5 — POST, uploads, DELETE, chunked, limite de taille (2–3 jours)

- [ ] **Limite** : si `Content-Length` > `client_body_size` → 413 immédiat, sans lire le corps, puis `Connection: close`. En chunked : 413 dès que le cumul dépasse.
- [ ] **Chunked** (`http/chunked.rs`) : décodeur à états `Size -> Data -> DataCrlf -> Trailer -> Done`, taille hex invalide → 400, alimenté au fil des `recv`.
- [ ] **POST brut** sur une route d'upload : enregistrer le corps dans un fichier (nom fourni ou généré), répondre 201 + `Location`.
- [ ] **multipart/form-data** : extraire `boundary`, découper les parties, lire `Content-Disposition` (`name`, `filename`), écrire chaque fichier. Nettoyer `filename` (pas de `/`, pas de `..`).
- [ ] Données binaires : tout traiter en `&[u8]`, jamais en `String` (sinon fichiers corrompus — audit Q21).
- [ ] **DELETE** : fichier existant dans la racine → 204 ; absent → 404 ; dossier ou hors racine → 403 ; méthode non permise → 405.
- [ ] Petite page `www/upload.html` avec un formulaire pour tester depuis le navigateur.

Tests : `curl -F file=@image.png`, puis `curl -o` et `cmp`/`sha256sum` ; `curl -H "Transfer-Encoding: chunked" --data-binary @f` ; `curl -X DELETE` avec et sans permission ; corps de 1 octet au-dessus/en dessous de la limite.

---

## Étape 6 — Cookies et sessions (1 jour)

- [ ] Parser l'en-tête `Cookie` (`a=b; c=d`).
- [ ] `session.rs` : `HashMap<String, Session { data, last_seen }>` ; id aléatoire lu dans `/dev/urandom` (une fois, hors epoll, ou via `getrandom` de libc), encodé en hex.
- [ ] Sans cookie valide → créer une session + `Set-Cookie: session_id=...; Path=/; HttpOnly`.
- [ ] Expiration des sessions inactives dans le balayage des timeouts.
- [ ] Démonstration : route `/session` (ou script CGI) qui affiche un compteur de visites qui augmente à chaque rechargement (audit Q22).

Tests : `curl -c jar -b jar` deux fois, le compteur augmente ; navigateur, onglet Application → Cookies.

---

## Étape 7 — CGI (2–3 jours)

- [ ] Déclenché si l'extension du fichier correspond à `cgi .py /usr/bin/python3` dans la route.
- [ ] `pipe2(O_NONBLOCK | O_CLOEXEC)` ×2 (stdin, stdout du script).
- [ ] `fork()` ; dans l'enfant **uniquement des appels async-signal-safe** : `dup2`, `chdir` dans le dossier du script, `execve(interpréteur, [interpréteur, script], env)`, `_exit(1)` si échec. Préparer `CString`/env **avant** le fork.
- [ ] Variables : `REQUEST_METHOD`, `QUERY_STRING`, `CONTENT_LENGTH`, `CONTENT_TYPE`, `PATH_INFO`, `SCRIPT_FILENAME`, `SCRIPT_NAME`, `SERVER_PROTOCOL`, `SERVER_NAME`, `SERVER_PORT`, `REMOTE_ADDR`, `GATEWAY_INTERFACE=CGI/1.1`, `HTTP_COOKIE` + autres `HTTP_*`.
- [ ] Dans le parent : enregistrer les deux pipes dans epoll ; écrire le corps (déjà décodé s'il était chunked) par morceaux sur `EPOLLOUT`, puis `close` → EOF pour le script.
- [ ] Lire la sortie sur `EPOLLIN` jusqu'à EOF ; parser les en-têtes CGI (`Content-Type`, `Status`, `Location`), construire la réponse HTTP (500 si sortie invalide ou code de sortie ≠ 0).
- [ ] `waitpid(pid, WNOHANG)` à chaque tour de boucle → pas de zombies.
- [ ] Timeout CGI (ex. 10 s) → `kill(SIGKILL)`, `waitpid`, réponse 504/500.
- [ ] Client déconnecté pendant le CGI → tuer le script et fermer les pipes.
- [ ] Scripts d'exemple : `cgi-bin/hello.py`, `cgi-bin/form.py` (lit stdin, affiche le POST), `cgi-bin/env.py`, `cgi-bin/loop.py` (boucle infinie pour tester le timeout).
- [ ] Bonus : deuxième interpréteur (`.sh` /bin/sh, `.pl` perl ou `.php`) — audit Q35.

Tests : GET avec query string, POST unchunked et chunked vers `form.py` (audit Q28), script qui plante, script infini.

---

## Étape 8 — Durcissement et timeouts (1–2 jours)

- [ ] Chaque `Connection` a `last_activity: Instant` ; balayage à chaque tour (epoll_wait timeout 1 s) : en-têtes non reçus en N s → 408 puis fermeture ; keep-alive inactif → fermeture silencieuse.
- [ ] Limites : taille des en-têtes, nombre d'en-têtes, longueur d'URI (414), nombre max de connexions.
- [ ] Revue `grep -rn "unwrap\|expect\|panic\|\[.*\]" src/` : remplacer les index qui peuvent déborder par `get()`.
- [ ] `accept` qui échoue avec `EMFILE` : ne pas planter, réessayer plus tard.
- [ ] Journal simple sur stderr : `méthode chemin -> statut (durée)`.
- [ ] Arrêt propre sur `SIGINT` (optionnel).

---

## Étape 9 — Tests (en continu, finalisés à la fin) (2 jours)

### Suite automatisée `tests/run_tests.sh` (bash + curl) ou `tests/test_server.py`
Lance le serveur avec `tests/test.conf`, exécute les cas, affiche PASS/FAIL, arrête le serveur.

| Catégorie | Cas |
| --- | --- |
| Statique | 200 sur fichier, index de dossier, MIME correct, 404, 301 dossier sans `/` |
| Sécurité | `/../../etc/passwd` → 403/404, `%2e%2e`, nom d'upload malveillant |
| Méthodes | GET/POST/DELETE autorisés, 405 + `Allow`, méthode inconnue → 501 |
| Requêtes invalides | ligne mal formée, sans `Host`, version inconnue → 400/505 ; le serveur répond encore ensuite |
| Corps | `Content-Length` sous/sur la limite → 200/413, chunked valide et invalide |
| Upload | multipart binaire puis téléchargement, comparaison `sha256sum` |
| Redirections | 301/302 + `Location` |
| Autoindex | on → listing, off → 403 |
| Vhosts | `--resolve` / `-H Host:` pour deux `server_name` sur le même port |
| Multi-ports | deux ports répondent |
| Erreurs custom | page personnalisée servie pour 404 |
| Cookies | `Set-Cookie` présent, compteur de session qui augmente |
| CGI | GET + query, POST unchunked, POST chunked, timeout, script en erreur → 500 |
| Keep-alive | deux requêtes sur la même connexion (`curl url url`) |
| Configs invalides | fichier absent, accolade manquante → message clair, code ≠ 0 ; un bloc `server` invalide (port invalide, port dupliqué) parmi des blocs valides → message clair, le bloc est ignoré, les autres serveurs répondent |

### Charge et fuites
- [ ] `siege -b -t30S 127.0.0.1:8080/` sur une page vide → availability ≥ 99,5 %.
- [ ] Pendant le siege : `watch -n1 "ls /proc/$(pidof localhost)/fd | wc -l"` doit rester stable.
- [ ] Pendant le siege : mémoire stable (audit Q33, « avec top ») : `top -p $(pidof localhost)` ou `watch -n1 "ps -o rss= -p $(pidof localhost)"`. La RSS ne doit pas grimper.
- [ ] `valgrind --leak-check=full ./target/debug/localhost config/default.conf` + quelques requêtes.
- [ ] `ss -tanp | grep 8080` après le test : pas de connexions bloquées en `CLOSE_WAIT`.

---

## Étape 10 — Préparation de l'audit (½ jour)

- [ ] `config/default.conf` qui montre tout : 2 serveurs, 3 ports, 2 `server_name` sur le même port, upload, delete, redirect, autoindex, CGI, pages d'erreur custom, `client_body_size` petit sur une route de test.
- [ ] Un site statique complet dans `www/` (HTML + CSS + images) pour le test navigateur (Q23–Q27).
- [ ] Mettre à jour le `README.md` : compilation, lancement, syntaxe de config, lancement des tests.
- [ ] Préparer des réponses orales et l'endroit précis du code pour :

| Q | Question d'audit | Où montrer / quoi répondre |
| --- | --- | --- |
| Q1 | Comment marche un serveur HTTP ? | `event_loop.rs` + schéma : accept → lecture requête → parsing → routage → réponse → keep-alive/close |
| Q2 | Quelle fonction de multiplexage, comment marche-t-elle ? | `net/epoll.rs` : le noyau garde la liste d'intérêt (`epoll_ctl`), `epoll_wait` ne renvoie que les fd prêts ; mode level-triggered |
| Q3 | Un seul epoll pour lire et écrire ? | une seule instance `Epoll`, un seul `wait` dans la boucle |
| Q4 | Pourquoi un seul epoll, comment ? | un seul point d'attente : aucun client ne bloque les autres, pas de famine, pas de thread ; tous les fd (listeners, clients, pipes CGI) sont dans la même instance |
| Q5 | Une seule lecture/écriture par client et par réveil ? | `handle_readable` / `handle_writable` |
| Q6–Q7 | Valeurs de retour vérifiées ? Client retiré sur erreur ? | wrappers `net/socket.rs`, `close_connection` |
| Q8 | Toute E/S passe par epoll ? | aucun `read`/`write` hors des handlers d'événements (sauf fichiers disque et config) |
| Q30 | Même port configuré plusieurs fois ? | validation de l'étape 4 : conflit détecté, bloc ignoré avec message |
| Q31 | Pourquoi le serveur reste debout si une config échoue ? | un bloc invalide ou un `bind` en échec n'affecte que son serveur ; les autres continuent de servir (étape 4) |

---

## Points d'attention (pièges fréquents)

1. `read`/`write` en boucle `while > 0` → interdit (une opération par réveil).
2. `EPOLLOUT` laissé actif en permanence → CPU à 100 %.
3. Corps binaire converti en `String` → uploads corrompus.
4. Oubli de `close` sur un chemin d'erreur → fuite de fd, siege échoue au bout de quelques milliers de requêtes.
5. Allocation dans l'enfant après `fork` → préparer tout avant.
6. `Content-Length` absent ou faux → le navigateur attend indéfiniment.
7. Préfixe de route mal découpé (`/up` capte `/upload`).
8. Pas de `waitpid` → zombies.
9. Lecture des fichiers disque : bloquante mais tolérée (les fichiers réguliers ne sont pas pris en charge par epoll) ; le dire à l'auditeur.

---

## Calendrier indicatif (~3 semaines)

| Semaine | Contenu |
| --- | --- |
| 1 | Étapes 0–3 : epoll, parsing HTTP, statique, erreurs |
| 2 | Étapes 4–6 : configuration, routage, vhosts, upload, chunked, DELETE, cookies |
| 3 | Étapes 7–10 : CGI, durcissement, siege/valgrind, suite de tests, préparation de l'audit |

Bonus en fin de parcours : second CGI ; réécriture en C/C++.
