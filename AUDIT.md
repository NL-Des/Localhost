# Préparation de l'audit

Pour chaque question : la réponse à donner à l'oral et l'endroit du code à montrer. Les numéros de ligne correspondent à l'état du dépôt à l'étape 10.

Avant l'audit :

```sh
cargo build --release
./target/release/localhost              # config/default.conf : ports 8080, 8081, 8082
python3 tests/test_server.py            # dans un autre terminal (ports 18080/18081)
```

---

## Q1 — Comment fonctionne un serveur HTTP ?

Le serveur ouvre un socket d'écoute par couple `host:port`. Il accepte les connexions, lit la requête texte (ligne de requête, en-têtes, corps), choisit un serveur et une route, construit une réponse et l'envoie. En HTTP/1.1, la connexion reste ouverte pour la requête suivante (keep-alive), sauf si le client envoie `Connection: close` ou si la requête était invalide.

Le schéma est sur la page `/pages/fonctionnement.html` du site de démonstration.

À montrer :

- la boucle : [event_loop.rs:112](src/server/event_loop.rs#L112) (`run`) ;
- la machine à états d'une connexion : [connection.rs:255](src/server/connection.rs#L255) (`advance`). Les états sont `ReadingHeaders → ReadingBody → Processing → WaitingCgi → Writing`, puis retour à `ReadingHeaders` si la connexion est en keep-alive ;
- le routage : [router.rs:104](src/http/router.rs#L104) (`check` : redirection → méthode → taille du corps).

## Q2 — Quelle fonction de multiplexage, et comment marche-t-elle ?

`epoll`. Le code est dans [net/epoll.rs](src/net/epoll.rs).

- `epoll_create1` crée l'instance ([epoll.rs:43](src/net/epoll.rs#L43)).
- `epoll_ctl` ajoute, modifie ou retire un descripteur de la liste d'intérêt, que le noyau conserve ([epoll.rs:65](src/net/epoll.rs#L65)). Le fd est rangé dans `event.u64`, donc `wait` le rend tel quel.
- `epoll_wait` bloque au plus 1 s et ne renvoie **que** les descripteurs prêts ([epoll.rs:78](src/net/epoll.rs#L78)). Contrairement à `select`/`poll`, on ne repasse pas toute la liste au noyau à chaque appel.
- Le mode utilisé est *level-triggered* (celui par défaut). Tant qu'un fd est prêt, il est resignalé à chaque `wait`. On peut donc ne faire qu'une opération par réveil sans rien perdre.

Le délai de 1 s permet de vérifier les timeouts même quand aucun client n'est actif.

## Q3 — Un seul epoll pour lire et écrire ?

Oui. Le serveur crée une seule instance `Epoll` ([event_loop.rs:71](src/server/event_loop.rs#L71)), et `run` ne contient qu'un seul appel `wait` ([event_loop.rs:120](src/server/event_loop.rs#L120)). L'intérêt lecture ou écriture est un drapeau par fd (`READ` = `EPOLLIN | EPOLLRDHUP`, `WRITE` = `EPOLLOUT`), pas une instance séparée.

## Q4 — Pourquoi un seul epoll, et comment ?

Il y a un seul point d'attente pour tout le serveur. Les sockets d'écoute, les clients et les pipes CGI sont tous dans la même instance. Le dispatch se fait selon la table qui connaît le fd ([event_loop.rs:205](src/server/event_loop.rs#L205)) :

- `listeners` : un `accept` ;
- `cgi_pipes` : lecture ou écriture vers un script ;
- `connections` : un client.

Ce modèle a trois avantages :

- aucun client lent ne bloque les autres ;
- aucun descripteur ne passe en famine ;
- le serveur n'a besoin ni de thread ni de verrou.

Un `epoll` par port ou par client obligerait à attendre sur plusieurs instances à la fois, ce qui est impossible sans threads.

L'intérêt est dynamique. `EPOLLOUT` n'est demandé que lorsqu'une réponse est prête ([connection.rs:158](src/server/connection.rs#L158) et `update_interest`, [event_loop.rs:431](src/server/event_loop.rs#L431)). Sinon, epoll réveillerait la boucle en permanence et le CPU monterait à 100 %.

## Q5 — Une seule lecture ou écriture par client et par réveil ?

Oui :

- [connection.rs:169](src/server/connection.rs#L169) `on_readable` : **un** `recv` de 16 Ko au plus, puis le parseur avance sur ce qu'il a ;
- [connection.rs:186](src/server/connection.rs#L186) `on_writable` : **un** `send` du reste de la réponse. Les gros fichiers sont lus par blocs de 64 Ko entre deux `EPOLLOUT` ;
- [event_loop.rs:395](src/server/event_loop.rs#L395) `accept_one` : **un** `accept4` par réveil du listener ;
- les pipes CGI : un `write` ou un `read` par événement ([event_loop.rs:274](src/server/event_loop.rs#L274)).

Le code ne contient aucune boucle `while recv() > 0`. Une requête incomplète reste dans `read_buf` jusqu'au réveil suivant.

## Q6 — Les valeurs de retour sont-elles vérifiées ?

Oui. Chaque appel libc passe par `cvt` ou `cvt_size` ([net/mod.rs:12](src/net/mod.rs#L12)) : `-1` devient `io::Error::last_os_error()` (`errno`). Les wrappers sont dans [socket.rs](src/net/socket.rs) (`listen_tcp`, `accept`, `recv`, `send`) et [epoll.rs](src/net/epoll.rs).

Les cas sont distingués :

- `EAGAIN`, `EWOULDBLOCK` et `EINTR` ne sont pas des erreurs : on réessaie au prochain réveil (`net::is_transient`) ;
- `recv` qui renvoie 0 signifie que le client a fermé ;
- `EMFILE` ou `ENFILE` sur `accept` : les listeners sont mis en pause 100 ms, et le serveur ne plante pas ([event_loop.rs:403](src/server/event_loop.rs#L403)).

## Q7 — Un client est-il retiré en cas d'erreur ?

Oui, toujours par `close_connection` ([event_loop.rs:450](src/server/event_loop.rs#L450)), le **seul** chemin de fermeture. Elle fait quatre choses :

1. `epoll_ctl(DEL)` ;
2. elle tue le CGI associé et ferme ses pipes ;
3. elle retire le client de la table ;
4. elle ferme le socket (`close` dans le `Drop` de `OwnedFd`).

Elle est appelée sur `EPOLLERR`/`EPOLLHUP`, sur `recv` = 0, sur une erreur d'E/S, sur un timeout et à la fin d'une réponse sans keep-alive.

Preuve en direct : `python3 tests/load_test.py` (ou `siege`) avec `ls /proc/$(pidof localhost)/fd | wc -l`. Le nombre reste stable, et `ss -tanp | grep 8080` ne montre aucun `CLOSE_WAIT`.

## Q8 — Toutes les E/S réseau passent-elles par epoll ?

Oui. Les `recv`/`send` sur les sockets et les `read`/`write` sur les pipes CGI ne se font que dans les handlers appelés par `dispatch`, après un événement epoll.

Deux exceptions sont autorisées par le sujet :

- **les fichiers disque** (pages statiques, uploads, pages d'erreur) : epoll ne prend pas en charge les fichiers réguliers (`epoll_ctl` renvoie `EPERM`), et ces lectures ne bloquent pas réellement ;
- **le fichier de configuration**, lu une seule fois au démarrage.

## Q30 — Même port configuré plusieurs fois ?

Le parseur détecte trois cas ([parser.rs:493](src/config/parser.rs#L493) `remove_conflicts`, [parser.rs:511](src/config/parser.rs#L511) `conflict`) :

- le même port deux fois dans un bloc : erreur de validation, le bloc est ignoré ;
- deux blocs sur le même `host:port` avec le même `server_name` : le second est ignoré ;
- deux blocs sur le même `host:port`, tous deux sans `server_name` : le second est ignoré.

Le message indique quel bloc est ignoré, et pourquoi.

Démonstration :

```sh
./target/release/localhost config/invalid/one_bad_server.conf
# server #3 ignoré : 127.0.0.1:8080 déjà utilisé par le server #1 (ligne 3), tous deux sans server_name
./target/release/localhost config/invalid/duplicate_port.conf
# server #1 ignoré : port 8080 répété dans le même server  (seul bloc : code 1)
```

Le même `host:port` avec des `server_name` **différents** est autorisé : ce sont des hôtes virtuels. Dans `default.conf`, `monsite.local` et `autre.local` partagent ainsi le port 8080.

## Q31 — Pourquoi le serveur reste-t-il debout si une config échoue ?

Le chargement a deux niveaux ([config/mod.rs:76](src/config/mod.rs#L76) `load`) :

- **Erreur de syntaxe** (fichier absent, accolade manquante) : le fichier entier est illisible. Le serveur affiche un message avec le numéro de ligne et s'arrête avec le code 1.
- **Erreur dans un bloc `server`** (port invalide, directive inconnue, conflit) : seul ce bloc est écarté (`server #2 ignoré : ...`), et les autres démarrent.

Il en va de même au démarrage : un `bind` qui échoue (port déjà pris) est signalé, puis ignoré ([event_loop.rs:74-80](src/server/event_loop.rs#L74-L80)). Le serveur ne s'arrête que s'il ne reste aucun listener.

Démonstration :

```sh
./target/release/localhost config/invalid/one_bad_server.conf   # un bloc ignoré, l'autre répond
./target/release/localhost config/invalid/missing_brace.conf    # message clair, code 1
```

---

## Autres points de l'audit

| Sujet | Réponse et code |
| --- | --- |
| Hôtes virtuels | Le serveur est choisi d'après l'en-tête `Host` sans le port ; sinon, c'est le premier déclaré. [router.rs:128](src/http/router.rs#L128). Test : `curl --resolve autre.local:8080:127.0.0.1 http://autre.local:8080/` |
| Choix de la route | Le préfixe le plus long l'emporte, coupé sur une frontière de segment. [router.rs:149](src/http/router.rs#L149) et [router.rs:158](src/http/router.rs#L158) |
| Pages d'erreur personnalisées | `error_page` dans la config. Si le fichier manque, la page par défaut générée en mémoire est servie ([handlers/error_page.rs](src/handlers/error_page.rs)) |
| Limite du corps | Un `Content-Length` trop grand reçoit 413 **sans lire le corps**. En chunked, 413 dès que le cumul dépasse la limite. Démo : route `/petit` (100 octets) |
| Méthodes | Une méthode non autorisée reçoit 405 avec l'en-tête `Allow`. Une méthode inconnue reçoit 501 |
| Upload | multipart découpé en `&[u8]`, sans jamais passer par `String`, donc sans corrompre les binaires ([http/multipart.rs](src/http/multipart.rs), [handlers/upload.rs](src/handlers/upload.rs)). Vérification : `cmp` après téléchargement |
| Chunked | Décodeur à états alimenté au fil des `recv` ([http/chunked.rs](src/http/chunked.rs)). Le CGI reçoit un corps déjà décodé et terminé par EOF |
| Cookies et sessions | Identifiant de 128 bits tiré de `getrandom`, table `session_id → données`, expiration lors du balayage des timeouts ([session.rs](src/session.rs)). Démo : `/session` |
| CGI | `pipe2` ×2, `fork`, puis dans l'enfant seulement `dup2`, `chdir` et `execve` ; tout est préparé avant le `fork` ([cgi/mod.rs:220](src/cgi/mod.rs#L220)). Les pipes passent dans le même epoll. `waitpid(WNOHANG)` à chaque tour évite les zombies ([event_loop.rs:335](src/server/event_loop.rs#L335)). Un script qui dépasse 10 s est tué (`SIGKILL`) et le client reçoit 504 |
| Second CGI | `.sh` avec `/bin/sh` : `/cgi-bin/hello.sh` |
| `SIGPIPE` | Ignoré au démarrage ([net/mod.rs:38](src/net/mod.rs#L38)), plus `MSG_NOSIGNAL` sur chaque `send` |
| Timeouts | En-têtes non reçus en 10 s : 408. Keep-alive inactif 10 s : fermeture silencieuse. Les valeurs sont dans [connection.rs:64-70](src/server/connection.rs#L64-L70) |
| Limites | En-têtes 8 Ko (431), 100 en-têtes, URI de 4096 octets (414), 768 connexions simultanées |
| Pas de panic | Section `[lints.clippy]` de [Cargo.toml](Cargo.toml) : `unwrap_used`, `expect_used`, `panic` et `indexing_slicing` sont interdits. Les index passent par `get()`. Vérification : `cargo clippy` |
| Disponibilité | `siege -b -t30S http://127.0.0.1:8080/` : objectif ≥ 99,5 %. Pendant le test, surveiller les fd et la RSS avec `watch` |
| Fuites | `valgrind --leak-check=full ./target/debug/localhost`, quelques requêtes, puis `Ctrl+C` : l'arrêt propre libère tout, et le rapport doit indiquer « definitely lost: 0 bytes » |

## Pièges à évoquer si l'auditeur les cherche

1. Aucun `read`/`write` en boucle : une opération par réveil.
2. `EPOLLOUT` n'est demandé que lorsqu'une réponse attend, ce qui évite de monopoliser le CPU.
3. Les corps binaires restent en octets, jamais en `String`.
4. Toutes les fermetures passent par `close_connection`, donc aucun fd ne fuit.
5. L'enfant du `fork` n'alloue rien : `CString` et `envp` sont préparés avant.
6. `Content-Length` est toujours présent et exact.
7. `/up` ne capte pas `/upload`.
8. `waitpid(WNOHANG)` à chaque tour : pas de zombies.
