# Le projet Localhost : un serveur HTTP en Rust

Lien de l'énnoncé de l'exercice : https://github.com/01-edu/public/tree/master/subjects/localhost/audit

lien vers la RFC 9112 : https://www.rfc-editor.org/rfc/rfc9112.html

Le but est d'écrire en Rust, sans framework, un serveur web comparable à une version simplifiée de **NGINX**. Un navigateur se connecte au serveur et envoie une requête HTTP. Le serveur renvoie une page, un fichier, une erreur ou le résultat d'un script.

Le projet couvre ce qui se passe côté serveur quand on tape une URL.

## Utilisation

### Compiler et lancer

Il faut Rust (édition 2024) et, pour le CGI, `python3` et `/bin/sh`.

```sh
cargo build --release
./target/release/localhost                       # lit config/default.conf
./target/release/localhost chemin/vers/autre.conf
```

Le serveur affiche les adresses ouvertes, puis une ligne par requête sur stderr (`127.0.0.1:53252 POST /cgi-bin/form.py -> 200 (34.1 ms)`). `Ctrl+C` l'arrête proprement : il tue les scripts CGI en cours et ferme toutes les connexions.

Une configuration invalide produit un message avec le numéro de ligne, jamais un plantage :

```
$ ./target/release/localhost config/invalid/missing_brace.conf
localhost : config/invalid/missing_brace.conf:1: bloc jamais fermé : '}' manquante
```

Une erreur de syntaxe arrête le programme (code 1). Un bloc `server` invalide est seulement écarté, et les autres démarrent (`config/invalid/one_bad_server.conf`).

### La démonstration de `config/default.conf`

| Adresse | Ce qu'elle montre |
| --- | --- |
| `http://127.0.0.1:8080/` | site statique complet (HTML, CSS, images) servi par `monsite.local` |
| `http://127.0.0.1:8081/` | le même serveur sur un second port |
| `curl -H "Host: autre.local" http://127.0.0.1:8080/` | virtual host : autre site sur le même port |
| `http://127.0.0.1:8082/` | `autre.local` seul sur un troisième port |
| `/pages` | 301 vers `/pages/`, qui sert `index.html` |
| `/docs/` et `/prive/` | même dossier : autoindex activé, puis désactivé (403) |
| `/nexiste` | page 404 personnalisée (`www/errors/`) |
| `/ancien`, `/temporaire`, `/rfc` | redirections 301, 302, et 302 vers un site externe |
| `/upload.html` | formulaire d'upload multipart et suppression (DELETE) |
| `/upload/` | fichiers envoyés (GET, POST, DELETE, 1 Mo maximum) |
| `/petit/` | POST limité à 100 octets : au-delà, 413 |
| `/session` | compteur de visites lié au cookie `session_id` |
| `/cgi-bin/hello.py?name=Ada` | CGI Python avec query string |
| `/cgi-bin/form.py` | CGI qui lit le corps d'un POST (chunked ou non) |
| `/cgi-bin/hello.sh` | second interpréteur (`/bin/sh`) |
| `/cgi-bin/crash.py`, `/cgi-bin/loop.py` | script en erreur (500), script infini (504 après 10 s) |

Quelques commandes pour l'audit :

```sh
curl -v -X POST -d x http://127.0.0.1:8080/                          # 405 + Allow: GET
curl -v -F file=@www/images/degrade.jpg http://127.0.0.1:8080/upload/  # 201 + Location
curl -s http://127.0.0.1:8080/upload/degrade.jpg | cmp - www/images/degrade.jpg
curl -v -X DELETE http://127.0.0.1:8080/upload/degrade.jpg            # 204
curl -v -H "Transfer-Encoding: chunked" --data-binary @README.md http://127.0.0.1:8080/cgi-bin/form.py
curl -c /tmp/jar -b /tmp/jar http://127.0.0.1:8080/session            # deux fois : le compteur augmente
curl -v --path-as-is http://127.0.0.1:8080/../../etc/passwd           # 403
```

### Syntaxe du fichier de configuration

Une directive par ligne (ou terminée par `;`). `#` commence un commentaire.

```
server {
    host 127.0.0.1                  # défaut : 127.0.0.1
    ports 8080 8081                 # obligatoire, 1 à 65535
    server_name monsite.local       # facultatif, plusieurs noms possibles
    error_page 404 ./www/errors/404.html
    error_page 500 502 504 ./www/errors/500.html
    client_body_size 10M            # octets, ou suffixe K, M, G ; défaut : 1M

    route /chemin {
        root ./www                  # dossier servi : /chemin/a.html -> ./www/a.html
        methods GET POST DELETE     # défaut : GET ; autre méthode -> 405
        index index.html            # fichier servi pour une URL de dossier
        autoindex on                # listing si pas d'index ; défaut : off
        client_body_size 100        # remplace la valeur du serveur pour cette route
        cgi .py /usr/bin/python3    # extension -> interpréteur (plusieurs lignes possibles)
    }
    route /ancien { redirect 301 /nouveau }   # code facultatif : 301 par défaut
    route /session { session on }             # page de démonstration des sessions
}
```

Une route sans `root` doit avoir un `redirect` ou `session on`. La route choisie est celle au préfixe le plus long, coupé sur une frontière de segment : `/up` ne capte pas `/upload`.

Plusieurs blocs `server` peuvent partager un `host:port` s'ils ont des `server_name` différents. L'en-tête `Host` choisit alors le serveur, et le premier déclaré répond par défaut. Le même port dans un bloc, ou deux blocs identiques sur un `host:port` (même nom, ou tous deux sans nom), constituent un conflit : le second bloc est ignoré avec un message.

### Les tests

Voir [Lancer les tests du projet](#lancer-les-tests-du-projet) plus bas. Les réponses préparées pour les questions de l'audit sont dans [AUDIT.md](AUDIT.md).

## Les contraintes techniques

Le serveur s'écrit en Rust, avec `libc` pour les appels système et aucune bibliothèque serveur.

| Contrainte | Ce que ça implique |
| --- | --- |
| Rust uniquement | Tout le serveur est écrit en Rust. |
| `libc` autorisé | Tu appelles directement les fonctions système : `socket`, `bind`, `listen`, `accept`, `epoll_create1`, `epoll_ctl`, `epoll_wait`, `fork`, `execve`, `pipe`… |
| `unsafe` avec modération | Les appels à `libc` sont `unsafe`. Isole-les dans de petites fonctions qui exposent une interface sûre. |
| Pas de tokio, hyper, nix, etc. | Aucune bibliothèque ne fait le travail à ta place : la boucle d'événements et le parseur HTTP sont à écrire toi-même. |

## Le principe : un seul thread, plusieurs clients

Le cœur du projet est une boucle `epoll` non bloquante qui sert tous les clients depuis un seul thread. Le sujet impose un seul processus et un seul thread, mais le serveur doit répondre à des centaines de clients en même temps.

Tu ne peux donc pas attendre qu'un client ait fini d'envoyer sa requête : ce `read()` bloquerait tout le serveur. La solution est le multiplexage d'E/S avec `epoll` :

1. Tous les sockets passent en mode non bloquant (`O_NONBLOCK`).
2. Tu les enregistres auprès d'`epoll` (`epoll_ctl`).
3. Une boucle unique appelle `epoll_wait`, qui indique quels sockets sont prêts à être lus ou écrits.
4. Tu traites uniquement ces sockets, sans jamais attendre, puis tu reviens à la boucle.

```
loop {
    events = epoll_wait(...)
    pour chaque event :
        si c'est un socket d'écoute    -> accept() un nouveau client
        si un client est lisible       -> read() ce qui est dispo, parser
        si un client est inscriptible  -> write() un morceau de la réponse
        si un pipe CGI est prêt        -> lire/écrire vers le CGI
    vérifier les timeouts
}
```

Deux règles du sujet découlent de ce modèle :

- **Toutes les lectures et écritures passent par epoll.** Tu ne fais un `read()` ou un `write()` que sur un descripteur qu'`epoll` vient de signaler comme prêt.
- **Un seul appel epoll par échange client/serveur.** À chaque réveil, tu fais une seule lecture ou écriture par descripteur, puis tu rends la main à la boucle. Pas de `while read() > 0` qui monopolise le thread.

Une requête peut donc arriver en plusieurs morceaux. Chaque connexion a besoin d'un tampon et d'une machine à états :

```
LectureEnTêtes -> LectureCorps -> Traitement -> ÉcritureRéponse -> (keep-alive ? retour au début : fermeture)
```

## Le protocole HTTP/1.1

Le serveur lit une requête texte (ligne de requête, en-têtes, corps) et renvoie une réponse de même structure. Exemple de requête :

```
POST /upload HTTP/1.1\r\n
Host: localhost:8080\r\n
Content-Type: multipart/form-data; boundary=xyz\r\n
Content-Length: 1234\r\n
Cookie: session_id=abc123\r\n
\r\n
...corps...
```

Exemple de réponse :

```
HTTP/1.1 200 OK\r\n
Content-Type: text/html\r\n
Content-Length: 512\r\n
Set-Cookie: session_id=abc123\r\n
\r\n
<html>...</html>
```

Ce que tu dois savoir gérer :

- **Le parsing** de la ligne de requête, des en-têtes (jusqu'au `\r\n\r\n`) et du corps.
- **Les méthodes GET, POST et DELETE.** GET sert un fichier, POST reçoit des données ou un upload, DELETE supprime une ressource.
- **Les uploads de fichiers**, en général en `multipart/form-data`. Il faut découper le corps selon le `boundary`.
- **Les corps « chunked »** (`Transfer-Encoding: chunked`). Le corps arrive en blocs `taille_hex\r\ndonnées\r\n`, terminés par `0\r\n\r\n`. Les corps « unchunked » se lisent avec `Content-Length`.
- **Les cookies et les sessions.** Tu envoies `Set-Cookie`, tu relis l'en-tête `Cookie`, et tu gardes en mémoire une table `session_id → données`.
- **Les bons codes de statut** : 200, 201, 204, 301/302, 400, 403, 404, 405, 413, 500…
- **Les pages d'erreur par défaut**, au minimum pour 400, 403, 404, 405, 413 et 500. La configuration doit pouvoir les remplacer par des pages personnalisées.
- **Le keep-alive.** En HTTP/1.1, la connexion reste ouverte par défaut et sert à plusieurs requêtes.

NGINX sert de référence : en cas de doute, envoie la même requête aux deux serveurs (`curl -v`) et compare les réponses.

## Robustesse : ne jamais planter

Un serveur qui ne plante jamais est l'exigence la plus importante en audit. En pratique :

- **Pas de `unwrap()` ni de `panic!`** sur des données venant du réseau ou du disque. Chaque erreur devient une réponse HTTP (400, 500…) ou une fermeture propre de la connexion.
- **Gérer `EAGAIN`/`EWOULDBLOCK`.** Ce n'est pas une erreur : ça signifie « réessaie plus tard ».
- **Ignorer `SIGPIPE`.** Sinon, écrire vers un client qui s'est déconnecté tue le processus.
- **Mettre des timeouts.** Chaque connexion garde l'horodatage de sa dernière activité, et la boucle ferme celles qui sont inactives depuis trop longtemps. `epoll_wait` doit donc avoir un timeout, pour ne pas rester bloqué indéfiniment.
- **Limiter la taille du corps.** Si `client_body_size` est dépassé, réponds 413 sans tout lire en mémoire.
- **Bloquer la sortie de la racine.** Une URL comme `/../../etc/passwd` doit être refusée (403 ou 404).
- **Aucune fuite mémoire et aucun descripteur oublié.** Toute connexion fermée doit être retirée d'`epoll` et fermée avec `close()`.

## Le CGI

Le CGI produit des pages dynamiques : le serveur exécute un programme externe selon l'extension du fichier et renvoie sa sortie au client. Une seule implémentation est demandée, Python étant le choix le plus courant.

1. Créer deux `pipe()` : un pour envoyer le corps au script, un pour lire sa sortie.
2. `fork()`. Dans le processus enfant : `dup2` les pipes sur stdin et stdout, `chdir` dans le dossier du script (pour que les chemins relatifs fonctionnent), puis `execve` de l'interpréteur avec le fichier en premier argument.
3. Passer les variables d'environnement CGI : `REQUEST_METHOD`, `QUERY_STRING`, `CONTENT_LENGTH`, `CONTENT_TYPE`, `PATH_INFO`, `SERVER_PROTOCOL`, etc.
4. Écrire le corps de la requête dans le stdin du script, puis fermer le pipe : le script reçoit EOF, qui marque la fin du corps.
5. Lire la sortie du script et la transformer en réponse HTTP.

Les pipes du CGI passent aussi par `epoll` et ne doivent pas bloquer la boucle. Il faut aussi récupérer les processus terminés (`waitpid` avec `WNOHANG`) pour éviter les zombies, et tuer un script qui dépasse le timeout.

## Le fichier de configuration

La configuration, inspirée de NGINX, décrit les serveurs, leurs ports et leurs routes. Tu choisis la syntaxe et tu écris le parseur. Exemple :

```
server {
    host 127.0.0.1
    ports 8080 8081
    server_name monsite.local
    error_page 404 ./www/errors/404.html
    client_body_size 10M

    route / {
        root ./www
        methods GET
        index index.html
        autoindex off
    }
    route /upload {
        root ./www/uploads
        methods GET POST DELETE
    }
    route /ancien {
        redirect /nouveau
    }
    route /cgi-bin {
        root ./cgi
        cgi .py /usr/bin/python3
    }
}
```

Ce que la configuration doit permettre :

- **Plusieurs serveurs et plusieurs ports.** Tu crées un socket d'écoute par couple `host:port`, tous dans le même `epoll`.
- **Les hôtes virtuels.** Plusieurs serveurs peuvent partager un `host:port`. Le bon se choisit grâce à l'en-tête `Host`. Si aucun `server_name` ne correspond, c'est le premier déclaré qui répond.
- **Les routes**, avec pour chacune :
  - les méthodes autorisées (sinon 405) ;
  - une redirection ;
  - une racine : `/test` → `/usr/Desktop` donne `/test/page.html` → `/usr/Desktop/page.html` ;
  - un fichier par défaut quand l'URL est un dossier ;
  - le listing de dossier (`autoindex`) activable ou non ;
  - un CGI par extension.
- **Les pages d'erreur personnalisées et la taille maximale du corps.**

Le sujet simplifie deux points : pas besoin de gérer les commentaires `#` ni les expressions régulières. La lecture du fichier de configuration se fait normalement, sans passer par `epoll`. Un fichier invalide doit produire un message d'erreur clair, pas un plantage.

## Les tests

Le serveur doit tenir une disponibilité d'au moins 99,5 % sous `siege` et être couvert par une suite de tests que tu sauras expliquer.

- **Test de charge avec `siege -b 127.0.0.1:8080`.** C'est ce test qui révèle les connexions mal fermées, les descripteurs qui fuient et les blocages.
- **Ta propre suite de tests**, dans le langage de ton choix (un script Python ou bash avec `curl` convient très bien). Elle doit couvrir les redirections, les mauvais fichiers de configuration, les pages statiques et dynamiques, les erreurs, les uploads, le chunked, les cookies, les méthodes interdites, les corps trop gros… Tu devras expliquer ces tests à l'auditeur.
- **Les fuites mémoire**, à vérifier avec `valgrind`. Surveille aussi le nombre de descripteurs ouverts (`ls /proc/<pid>/fd | wc -l`) pendant un `siege`.

**Attention :** n'utilise `siege` que sur ton propre serveur. Le lancer sur un site sans autorisation revient à une attaque par déni de service.

### Lancer les tests du projet

```sh
cargo build --release
cargo test                              # tests unitaires (parseurs, config, routage…)
python3 tests/test_server.py            # suite de bout en bout, ~15 s
python3 tests/test_server.py --fast     # sans les tests qui attendent un timeout
python3 tests/test_server.py cgi corps  # seulement certaines catégories
python3 tests/load_test.py              # charge façon siege -b + fuites de fd/mémoire
python3 tests/load_test.py --close      # une connexion TCP par requête
```

`tests/test_server.py` démarre le serveur avec `tests/test.conf` (ports 18080 et 18081, site dans `tests/www/`, uploads dans `tests/tmp/`). Il envoie de vraies requêtes sur des sockets, y compris des requêtes volontairement invalides, et affiche PASS ou FAIL par cas. À la fin, il vérifie que le serveur tourne encore et qu'aucun descripteur n'a fui. Il n'a besoin que de la bibliothèque standard de Python.

`tests/load_test.py` envoie des requêtes en boucle depuis N clients pendant T secondes. Il relève chaque seconde le nombre de fd et la RSS du serveur. À la fin, il affiche la disponibilité (objectif ≥ 99,5 %) et le nombre de connexions restées en `CLOSE_WAIT`. Pour viser un serveur déjà lancé : `--pid $(pidof localhost) --port 8080`.

Avec les outils de l'audit :

```sh
siege -b -t30S http://127.0.0.1:8080/
watch -n1 "ls /proc/$(pidof localhost)/fd | wc -l; ps -o rss= -p $(pidof localhost)"
valgrind --leak-check=full ./target/debug/localhost config/default.conf
ss -tanp | grep 8080                    # pas de CLOSE_WAIT après le siege
```

## Architecture

Un module par responsabilité garde le code lisible. Les appels `unsafe` à `libc` sont isolés dans `net/` et `cgi/`.

```
src/
├── main.rs          // lit la config, ignore SIGPIPE, lance la boucle
├── error.rs         // type d'erreur commun (E/S, configuration)
├── log.rs           // journal : démarrage sur stdout, accès et erreurs sur stderr
├── config/          // lexer + parseur (parser/) du fichier de configuration, validation
├── net/             // wrappers sûrs autour de libc : socket, epoll, signaux
├── server/
│   ├── event_loop/  // boucle epoll : accept, dispatch, CGI, timeouts, fermeture
│   ├── connection/  // machine à états d'un client : lecture, avancement, réponse
│   ├── cgi_table.rs // tables des scripts CGI en cours et de leurs pipes
│   └── timeout.rs   // cadence du balayage des timeouts
├── http/
│   ├── request/     // parsing incrémental (ligne, en-têtes, URI, corps)
│   ├── chunked/     // décodeur Transfer-Encoding: chunked
│   ├── multipart/   // découpage multipart/form-data
│   ├── response/    // construction et sérialisation des réponses
│   └── router/      // choix du serveur et de la route, méthodes, redirections
├── handlers/        // fichiers statiques, autoindex, upload/, delete, erreurs, session
├── cgi/             // préparation, fork/execve/pipes, analyse de la sortie du script
└── session/         // table session_id -> données, cookies
www/                 // site de démonstration
cgi-bin/             // scripts CGI d'exemple
config/              // default.conf + configurations invalides
tests/               // suite de bout en bout et test de charge
```

## Ordre conseillé

Commence par la boucle `epoll`, puis branche HTTP, la configuration et le CGI dessus.

1. Un serveur qui répond « Hello » sur un seul port, en mode bloquant, pour comprendre les sockets.
2. Passage au non bloquant avec `epoll`, plusieurs clients en même temps.
3. Parsing HTTP incrémental, service de fichiers statiques, pages d'erreur.
4. Parseur de configuration, plusieurs ports et serveurs, routes.
5. POST et uploads, DELETE, chunked, limite de taille.
6. Cookies et sessions.
7. CGI.
8. Timeouts, durcissement, `siege`, `valgrind`, suite de tests.

La stabilité (jamais de plantage, 99,5 % sous `siege`) est le critère principal de l'audit.