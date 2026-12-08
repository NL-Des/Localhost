# Le projet Localhost : un serveur HTTP en Rust

Lien de l'énnoncé de l'exercice : https://github.com/01-edu/public/tree/master/subjects/localhost/audit

lien vers la RFC 9112 : https://www.rfc-editor.org/rfc/rfc9112.html

Le but est d'écrire en Rust, sans framework, un serveur web comparable à une version simplifiée de **NGINX**. Un navigateur se connecte au serveur et envoie une requête HTTP. Le serveur renvoie une page, un fichier, une erreur ou le résultat d'un script.

Le projet couvre ce qui se passe côté serveur quand on tape une URL.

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

## Architecture suggérée

Un module par responsabilité garde le code lisible et isole les appels `unsafe` dans `net/`.

```
src/
├── main.rs          // lit la config, lance la boucle
├── config/          // parseur du fichier de configuration
├── net/             // wrappers sûrs autour de libc : socket, epoll
├── server/          // boucle d'événements, table fd -> Connection, timeouts
├── http/
│   ├── request.rs   // parsing incrémental (en-têtes, chunked, multipart)
│   ├── response.rs  // construction des réponses, codes de statut
│   └── router.rs    // choix du serveur et de la route, méthodes, redirections
├── handlers/        // fichiers statiques, autoindex, upload, delete
├── cgi/             // fork/execve/pipes
└── session.rs       // cookies et sessions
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