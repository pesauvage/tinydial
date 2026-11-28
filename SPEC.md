# SCVC — Spécification v1

**SCVC** (*Spotify Connect Volume Control*) est une petite app de barre de menu (macOS) /
zone de notification (Windows). Elle pilote la musique (volume, lecture) via des
**raccourcis clavier globaux**.

Elle fonctionne **en local par défaut**, sans compte ni configuration :
- l'**app Spotify** de l'ordinateur (AppleScript sur macOS, contrôles média de Windows),
  y compris quand elle fait jouer un autre appareil (enceinte Spotify Connect ou Google
  Cast, TV…) ;
- les enceintes **Sonos** du réseau local (UPnP). L'API Spotify refuse de les piloter
  (§9, étape 0).

Un **mode API Spotify**, optionnel et sans garantie, couvre en plus les appareils Spotify
que l'ordinateur ne pilote pas (téléphone, enceintes Connect/Cast…). Il demande un compte
Premium et une app Spotify Developer personnelle (§3).

C'est un projet perso, open source, ultra-léger. Ce n'est pas un produit Spotify et il
n'est pas affilié à Spotify.

## 1. Périmètre

### Plateformes
- **macOS 13+** (build universel Apple Silicon + Intel) et **Windows 10/11**.
- Linux : hors périmètre (raccourcis globaux non fiables sous Wayland).

### Modes de pilotage
| Mode | Ce qu'il pilote | Prérequis |
|---|---|---|
| **Local** (par défaut, toujours actif) | L'app Spotify de l'ordinateur, et l'appareil qu'elle pilote en Spotify Connect ; les Sonos du réseau local | L'app Spotify desktop, lancée ; être sur le même réseau que les Sonos. Ni compte développeur, ni token. Non testé avec un compte Spotify Free |
| **API Spotify** (optionnel, désactivé par défaut) | En plus : l'appareil Spotify actif, même sans app Spotify lancée sur l'ordinateur (téléphone, enceintes Connect/Cast…) | Compte **Spotify Premium** (l'API l'exige, et depuis 2026 le propriétaire d'une app en mode développement aussi) ; une **app Spotify Developer personnelle** (Client ID, §3) |

Le mode API s'active dans les Réglages (§7), qui affichent cet avertissement :

> Mode avancé, sans garantie. Il demande un compte Spotify Premium et la création d'une
> app Spotify Developer, et il faut se reconnecter tous les 6 mois. Certains appareils le
> refusent (les Sonos notamment), et Spotify change régulièrement les règles de cette
> API.

### Actions v1
| Action | App Spotify locale (macOS, §4) | Sonos (UPnP, §4) | API Spotify (§4) |
|---|---|---|---|
| Volume + / Volume − | `sound volume` (lecture, puis écriture) | `SnapshotGroupVolume` puis `SetRelativeGroupVolume` | `GET /me/player` (si nécessaire) puis `PUT /me/player/volume?volume_percent=X` |
| Play / Pause (bascule) | `playpause` | `GetTransportInfo` puis `Play` ou `Pause` | `GET /me/player` puis `PUT /me/player/play` ou `PUT /me/player/pause` |
| Suivant | `next track` | `Next` | `POST /me/player/next` |
| Précédent | `previous track` (le retour au début du morceau est intégré) | `Previous` ou `Seek` | `POST /me/player/previous` ou `seek` |

- Windows : l'app Spotify locale passe par les contrôles média de Windows (SMTC) pour
  play/pause, suivant, précédent et le titre. Le volume est celui de Spotify dans le
  mélangeur de volume de Windows. À valider en tâche C2 (§9).
- Toutes les requêtes `GET /me/player` passent `additional_types=episode` pour avoir les
  titres des podcasts.
- Hors v1 : mute, liker un morceau, shuffle/repeat, changement d'appareil, touches média
  matérielles, choix manuel de la cible, regroupement des Sonos.

### Cible des commandes
Les raccourcis pilotent **une seule cible** à la fois. Elle est choisie à chaque action,
dans cet ordre :
1. un **groupe Sonos en lecture** (`PLAYING` ou `TRANSITIONING`). S'il y en a plusieurs :
   celui piloté en dernier, sinon le premier par ordre alphabétique ;
2. sinon, l'**app Spotify locale**, si elle est en lecture ;
3. sinon (mode API), un **appareil Spotify en lecture** (`is_playing`, et non
   restreint) ;
4. sinon, la **dernière cible pilotée**, si elle existe encore. C'est ce qui permet de
   relancer avec Play un lecteur qu'on vient de mettre en pause ;
5. sinon, l'**app Spotify locale**, si elle est lancée ;
6. sinon (mode API), l'**appareil Spotify actif**, s'il n'est pas restreint ;
7. sinon, un **groupe Sonos en pause ou arrêté** qui a une source (le premier par ordre
   alphabétique). « Arrêté » compte aussi, car une radio Sonos s'arrête au lieu de se
   mettre en pause (décision du 28/11/2026) ;
8. sinon : « Aucun lecteur trouvé ».

La dernière cible pilotée est gardée en mémoire seulement. Le menu du tray affiche la
cible courante (§6).

Quand l'app Spotify de l'ordinateur joue sur une Sonos en Spotify Connect, les deux sont
« en lecture » : la règle 1 choisit la Sonos, car l'UPnP est plus rapide (~20 ms contre
~400 ms).

**SCVC ne lance jamais Spotify.** Avant tout Apple Event, l'app vérifie que Spotify
tourne (`NSRunningApplication`, `com.spotify.client`), car `tell application "Spotify"`
le lancerait.

Côté API Spotify :
- on vise toujours **l'appareil actif**, sans passer de `device_id` ;
- si `device.supports_volume == false` ou si `device.volume_percent` est nul, les
  actions volume affichent « Volume non contrôlable sur cet appareil » ;
- un appareil restreint (`is_restricted`) n'est jamais une cible. Quand c'est une Sonos
  en Spotify Connect, elle est pilotée en UPnP par les règles ci-dessus.

## 2. Stack et budget ressources

- **Rust + Tauri v2** :
  - icône tray native ;
  - `tauri-plugin-global-shortcut` pour les raccourcis ;
  - `tauri-plugin-autostart` pour le lancement au démarrage ;
  - `tauri-plugin-single-instance` pour empêcher deux instances.
- Les raccourcis sont **enregistrés auprès de l'OS** (`RegisterEventHotKey` sur macOS,
  `RegisterHotKey` sur Windows). Il n'y a **aucun hook clavier**, donc aucune permission
  Accessibilité ou Surveillance des saisies.
- `reqwest` (rustls, **timeout de 5 s** par requête), `serde` + `toml`, `tracing` pour les
  logs.
- **App Spotify locale** :
  - macOS : **Apple Events envoyés directement** depuis le processus
    (`NSAppleEventDescriptor sendEventWithOptions:timeout:error:`, codes tirés de
    `Spotify.sdef`), adressés au PID de Spotify, timeout de 3 s, appels sérialisés. Ni
    `osascript` (~100 ms de lancement de processus par commande), ni `NSAppleScript` :
    hors du thread principal, il échouait (erreurs -1708/-1751 en concurrence, timeouts
    ou réponses en retard de 0,5–1 s), et sur le thread principal il bloquerait l'OSD
    (B2, 28/11/2026). Il faut la permission **Automatisation** (« SCVC souhaite
    contrôler Spotify »), avec `NSAppleEventsUsageDescription` dans `Info.plist`, et
    l'entitlement `com.apple.security.automation.apple-events` (*hardened runtime*) ;
  - Windows : `GlobalSystemMediaTransportControlsSessionManager` (WinRT) et
    `ISimpleAudioVolume` (Core Audio), via le crate `windows`.
- **Sonos**, sans crate Sonos tierce :
  - SOAP en HTTP local (port 1400) avec `reqwest`, **timeout de 2 s** ;
  - découverte SSDP par un `UdpSocket` de la bibliothèque standard ;
  - XML lu avec `quick-xml`.
  - macOS : il faut la permission **Réseau local** (`NSLocalNetworkUsageDescription`
    dans `Info.plist`), demandée à la première découverte.
- **OSD natif**, sans webview :
  - macOS : `NSPanel` via `objc2` ;
  - Windows : fenêtre Win32 en couches via le crate `windows`.
- Une seule webview : la fenêtre **Réglages**, en HTML/CSS/TS vanilla. Elle est créée à
  l'ouverture et **détruite à la fermeture**.

### Validation de la stack (étape 1) — ✅ Tauri retenu
Mesuré le 24/11/2026 sur macOS, build release. On mesure l'empreinte réelle
(`footprint`, équivalent à « Mémoire » dans le Moniteur d'activité), pas le RSS, qui
compte aussi les bibliothèques système partagées.

| Situation | RAM réelle | CPU | Réveils / s |
|---|---|---|---|
| Repos, Réglages jamais ouverts | **14 Mo** | 0,00 % | 0 |
| Réglages ouverts | ~56 Mo (app 27 + WebKit GPU 11, WebContent 12, Networking 6) | 0,00 % | 1 |
| Repos après fermeture des Réglages | **~31 Mo** (app 25 + WebKit Networking 6) | 0,00 % | 2 |

- Après fermeture, le processus WebContent s'arrête tout de suite et le processus GPU au
  bout d'environ 1 à 2 min. Le processus **Networking reste** jusqu'à ce qu'on quitte
  l'app, et l'app garde environ 11 Mo, car WebKit reste chargé.
- Décision : **Tauri retenu**. Le surcoût est d'environ 17 Mo, uniquement après une
  ouverture des Réglages, sans coût CPU. En échange, Tauri apporte la fenêtre Réglages en
  HTML, le packaging et les plugins.
- **Option** à décider en tâche D3 (§9) : ouvrir les Réglages dans un **processus séparé**
  (`scvc --settings`), qui s'arrête à la fermeture de la fenêtre. L'app principale ne
  charge alors jamais WebKit et reste à 14 Mo. Coût : un peu de communication entre les
  deux processus (rechargement de la config et du token, pause des raccourcis pendant la
  capture).
- Windows (WebView2) : à mesurer en tâche C4 (§9).

### Pièges Tauri à traiter
- L'app ne doit pas quitter quand la dernière fenêtre se ferme : `prevent_exit` sur
  `ExitRequested`.
- macOS : installer un menu Édition (masqué), sinon Cmd+C / Cmd+V ne marchent pas dans
  la webview des Réglages.
- macOS (`LSUIElement`) : activer explicitement l'app à l'ouverture des Réglages pour
  amener la fenêtre au premier plan.
- Windows : WebView2 installé via le bootstrapper NSIS si absent (Windows 10).

## 3. Authentification Spotify (mode API)

Cette section ne concerne que le mode API (§1). En mode local, il n'y a ni compte, ni
token.

### Pourquoi chaque utilisateur fournit son Client ID
En mode développement, une app Spotify est limitée à **5 utilisateurs**, et Spotify
n'accorde plus le mode étendu aux projets perso. Chaque utilisateur crée donc **sa propre
app** sur https://developer.spotify.com/dashboard :
- **Nom de l'app** : libre, mais **ne pas commencer par « Spot »** (Developer Policy).
  Exemple suggéré : « SCVC perso ».
- **Redirect URI** : `http://127.0.0.1:8765/callback`, à l'identique. Spotify compare
  la chaîne exacte. Le dashboard refuse l'adresse sans port, ainsi que `localhost`.
  Piège du guide : après « Add », il faut cliquer sur **Save** en bas de la page.
- **API** : Web API.

Le README contient un guide pas à pas avec captures. Avant d'ouvrir le navigateur,
l'app vérifie le format du Client ID (32 caractères hexadécimaux).

### Flux : Authorization Code + PKCE (pas de client secret)
1. Activation du mode API dans les Réglages : l'onglet « Mode API Spotify » affiche
   l'avertissement (§1), le guide et le champ Client ID.
2. Clic sur « Se connecter avec Spotify » :
   - génération du `code_verifier`, du `code_challenge` (S256) et d'un `state` aléatoire ;
   - serveur de callback lié à **`127.0.0.1` uniquement**, sur le port
     **`redirect_port`** (8765 par défaut, configurable dans le TOML). Ce port doit
     correspondre à la Redirect URI déclarée. Si le port est occupé, l'app affiche
     « Port 8765 occupé : fermez l'app qui l'utilise ou changez `redirect_port` (et la
     Redirect URI) » ;
   - ouverture du navigateur sur `/authorize`, avec
     `redirect_uri=http://127.0.0.1:<redirect_port>/callback`.
3. Scopes : `user-read-playback-state user-modify-playback-state`.
4. Règles du serveur de callback :
   - il n'accepte qu'**une seule** requête `GET /callback` ;
   - `state` différent : réponse 400 ;
   - `?error=access_denied` : message « Connexion annulée » ;
   - il s'arrête après le callback, après 5 min, à la fermeture des Réglages ou à un
     nouveau clic sur « Se connecter » ;
   - en cas de succès : `POST /api/token`, et le navigateur affiche « Connecté, vous
     pouvez fermer cet onglet ».
5. **Stockage : fichier sécurisé** (`token.json`), dans le dossier de données de l'app
   (§7). Il contient `refresh_token` et `authorized_at`.
   - macOS : permissions **`0600`**, dossier en `0700`.
   - Windows : contenu chiffré avec **DPAPI** (`CryptProtectData`, portée utilisateur),
     dans `%APPDATA%`.
   - Écriture atomique : fichier temporaire, puis rename.
   - **Vérification au démarrage** (macOS) : si les permissions de `token.json` ou du
     dossier sont plus larges que `0600` / `0700`, elles sont corrigées et un
     avertissement est écrit dans le log.
   - **Exclusion des sauvegardes** (macOS) : `token.json` est marqué exclu de Time
     Machine (`NSURLIsExcludedFromBackupKey`, ou `tmutil addexclusion`). Sur Windows, le
     chiffrement DPAPI rend une copie inutilisable sur une autre machine.
   - L'access token reste **en mémoire uniquement**.
   - Pourquoi un fichier et pas le trousseau ou le Credential Manager : un seul code
     pour les deux OS, pas d'invite du trousseau à chaque mise à jour d'une app signée
     ad-hoc, et un token à faible enjeu (§3, *Modèle de sécurité*).
6. **Refresh** :
   - déclenché 60 s avant l'expiration, ou sur un 401 (un seul retry) ;
   - **sérialisé par un mutex** : un seul refresh à la fois, les autres attendent le
     résultat ;
   - si la réponse contient un nouveau `refresh_token`, il est persisté ; sinon l'ancien
     est conservé ;
   - **seul `400 invalid_grant` déconnecte** : purge du token, état « Reconnexion
     nécessaire », pas de nouvel essai ;
   - erreur réseau ou 5xx : état « Hors ligne », token conservé, nouvel essai à la
     prochaine action ou au prochain poll.
7. **Expiration à 6 mois** : depuis juin 2026, les refresh tokens expirent 6 mois après
   l'autorisation initiale, et le refresh ne prolonge pas cette durée.
   - L'app connaît l'échéance grâce à `authorized_at`.
   - À **J-7**, l'icône du tray prend une pastille et le menu affiche « Reconnexion
     requise avant le JJ/MM — Se reconnecter… ».
   - La reconnexion se fait en un clic : le Client ID est conservé.
8. Déconnexion depuis les Réglages : suppression de `token.json`.

### Modèle de sécurité
Ce modèle sera repris dans une section **Sécurité** du README.

**Ce que le stockage protège :**
- contre les autres comptes utilisateurs de la machine ;
- contre le vol du disque (avec FileVault ou BitLocker, et DPAPI sur Windows) ;
- contre les fuites par sauvegarde.

**Ce qu'il ne protège pas :** un programme malveillant qui tourne sous la session de
l'utilisateur. C'est le même modèle que `gh` ou `~/.aws/credentials`.

**Impact d'un token volé** :
- possible : voir et contrôler la lecture (pause, morceau, volume) ;
- impossible : accéder à l'email, aux playlists, à l'historique ou au compte ;
- durée : 6 mois au maximum.

**Révocation** : spotify.com → Compte → *Gérer les apps* → supprimer l'accès de l'app,
ou supprimer l'app dans le dashboard Spotify Developer.

## 4. Comportements

### File de commandes
Toutes les commandes, vers Spotify comme vers les Sonos, passent par **une seule file
sérialisée**. L'API Spotify ne garantit pas l'ordre d'exécution des requêtes
concurrentes.

### Volume ± (incrément configurable, 5 % par défaut)
Cette logique est commune aux trois lecteurs. « Lire » et « écrire » le volume
désignent les appels propres à chaque lecteur (§1 *Actions v1*).

État local :
- `known_volume` : dernier volume connu et son horodatage ;
- `pending_delta` : somme des appuis non encore envoyés.

1. **Appui** :
   - `pending_delta += ±step` ;
   - l'OSD affiche **immédiatement** `clamp(known_volume + pending_delta)` ;
   - si `known_volume` date de plus de 2 s, ou n'existe pas, une lecture du volume est
     lancée **en parallèle**. Au retour, `known_volume` est remplacé et l'OSD corrigé.
   - Au tout premier usage, sans aucun volume connu, l'OSD attend cette lecture.
2. **Envoi** : écriture de `clamp(known_volume + pending_delta, 0, 100)` (relative pour
   les Sonos, §4 *Sonos*), puis `pending_delta = 0`. Si la cible est égale au volume
   connu (déjà à 0 ou à 100 %), rien n'est envoyé, mais l'OSD s'affiche quand même.
   L'envoi part :
   - **150 ms** après le dernier appui (debounce) ;
   - ou au plus tard **300 ms** après le premier appui non envoyé (plafond). Une touche
     maintenue, avec l'auto-répétition de l'OS, produit donc un envoi toutes les 300 ms.
3. **Après une écriture réussie**, la valeur envoyée fait foi pendant **3 s** : un poll
   ne l'écrase pas (Spotify Connect et Cast propagent le volume avec du retard). Inutile
   pour les Sonos.
4. **En cas d'échec** : OSD d'erreur, puis `known_volume` est invalidé.

L'auto-répétition (touche maintenue) est **voulue** pour le volume. Spike de l'étape 3 :
sur macOS, un raccourci global maintenu ne produit **qu'un** `Pressed` puis un
`Released`, sans aucune répétition de l'OS. SCVC répète donc lui-même :
- uniquement pour Volume + et Volume − ;
- délai et cadence de répétition de l'utilisateur (`NSEvent.keyRepeatDelay` et
  `keyRepeatInterval` ; mesuré : 500 ms puis ~87 ms) ;
- arrêt au `Released`, ou dès qu'un modificateur du raccourci est relâché (macOS ne
  signale pas ce relâchement : vérifié à chaque répétition via
  `NSEvent.modifierFlags`), avec un arrêt de sécurité après 10 s ;
- si l'OS répète lui-même (Windows, à vérifier), les `Pressed` répétés sont ignorés
  pendant que notre répétition tourne.

### App Spotify locale
Validé sur macOS par le spike (§9, étape 0). Windows : à valider en tâche C2 (§9).

- **Détection** : Spotify doit être lancé (macOS : `NSRunningApplication`,
  `com.spotify.client` ; Windows : session SMTC de Spotify). SCVC ne lance jamais
  Spotify.
- **État** : `player state`, `sound volume`, `player position`, ainsi que le titre et
  l'artiste de `current track`.
- **Volume** : logique *Volume ±*, avec `sound volume`.
  - **Défaut de Spotify** : `set sound volume to N` donne N − 1 à la relecture (sauf
    pour 100). SCVC écrit donc N + 1, plafonné à 100 (une cible de 99 se relit donc
    100).
  - Ne relire le volume qu'au moins ~300 ms après une écriture : une relecture immédiate
    renvoie une valeur intermédiaire.
- **Play / Pause** : `playpause`.
- **Suivant** : `next track`. Sur un appareil Spotify Connect en pause, il relance
  aussi la lecture.
- **Précédent** : `previous track` reproduit déjà le comportement du client : retour au
  début du morceau après ~3 s de lecture, sinon morceau précédent. Pas de `Seek` à
  gérer.
- **Spotify Connect** : quand l'app de l'ordinateur pilote un autre appareil,
  `player state` et le titre décrivent cet appareil, et Spotify lui transmet les
  commandes. Vérifié pour toutes les commandes sur une enceinte Google Cast (~130 ms),
  et pour le volume sur la Sonos (~400 ms). **Aucun backend Cast n'est donc
  nécessaire.**
- **Erreurs** :
  - permission Automatisation refusée (erreur `-1743`) : « Autorisez SCVC à contrôler
    Spotify : Réglages Système → Confidentialité et sécurité → Automatisation » ;
  - Spotify fermé entre le choix de la cible et l'envoi de la commande : « Spotify
    n'est pas lancé » ;
  - autre échec : « Spotify ne répond pas », avec le détail dans le log.
- **Windows** : SMTC pour play/pause, suivant, précédent et le titre. Le volume est
  celui de Spotify dans le mélangeur de Windows (`ISimpleAudioVolume`), distinct du
  curseur interne de Spotify. À vérifier : le comportement de « Précédent » et le cas
  Spotify Connect.

### API Spotify : Play / Pause
1. **`GET /me/player` frais** avant chaque bascule. On accepte la latence pour ne pas
   basculer sur un état périmé (pause faite depuis le téléphone, par exemple).
2. `is_playing` → `pause`, sinon `play`.
3. Sur un 403 `Restriction violated` : un nouveau `GET` puis un seul nouvel essai.
   Ensuite, OSD « Action impossible sur cet appareil ».
   - *Spike* : `pause` sur un lecteur déjà en pause renvoie
     `403 "Player command failed: Restriction violated"`, avec `reason: "UNKNOWN"` (motif
     non documenté).

### API Spotify : Suivant / Précédent
- Si `actions.disallows` interdit l'action : OSD « Action non disponible ».
- Après l'action, rafraîchissement de l'état à **~400 ms**, puis à **~1 s** si le morceau
  n'a pas changé (Cast est lent). L'OSD affiche ensuite « ⏭ Titre – Artiste ».
- **Précédent** : reproduire le client Spotify.
  - Si `progress_ms > 3000` : `PUT /me/player/seek?position_ms=0` (même scope), OSD
    « ⏮ Début du morceau ».
  - Sinon : `POST /me/player/previous`.
  - *Spike* : l'API passe **toujours** au morceau précédent, même à 129 s du début. Le
    retour au début du morceau est donc à notre charge.

### API Spotify : états du lecteur
| État | Comportement |
|---|---|
| 204 sur `GET /me/player` | « Aucun appareil actif » |
| `item` nul (pub, session privée, transition) | Pas de titre affiché, contrôles inchangés |
| `device.is_restricted == true` | « Appareil non contrôlable à distance », sauf si une Sonos peut être pilotée (§1 *Cible des commandes*) |
| `supports_volume == false` | Actions volume : « Volume non contrôlable sur cet appareil » |

### API Spotify : réponses HTTP
| Code | Comportement |
|---|---|
| 2xx | Succès. On ne parse **pas** le corps des commandes : il est parfois non-JSON. |
| 401 | Refresh du token (§3) puis un seul nouvel essai |
| 403 `PREMIUM_REQUIRED` | « Spotify Premium requis » |
| 403 autre (`Restriction violated`, `reason` souvent `UNKNOWN`) | Voir Play/Pause ; sinon « Action impossible sur cet appareil ». Ne **jamais** afficher « Premium requis » sur ce cas |
| 404 `NO_ACTIVE_DEVICE` | « Aucun appareil actif » |
| 404 autre | « Erreur Spotify (404) », enregistré dans le log |
| 429 | Respect du `Retry-After`, plafonné à 60 s ; polling suspendu ; actions ignorées avec « Trop de requêtes » |
| 5xx | Un nouvel essai après 400 ms, puis « Spotify indisponible » |
| Réseau / timeout | « Hors ligne » |

### Sonos
Pilotage en UPnP/SOAP sur le port 1400, validé par le spike Sonos (§9, étape 0).

- **Découverte** :
  - SSDP (`urn:schemas-upnp-org:device:ZonePlayer:1`) au démarrage, au réveil, après un
    changement de réseau, et quand une enceinte connue ne répond plus ;
  - puis `GetZoneGroupState`, sur n'importe quelle enceinte, qui donne les groupes, leur
    coordinateur et le nom des pièces ;
  - repli : adresses IP saisies à la main dans le TOML (`sonos_hosts`, §7), pour les
    réseaux qui filtrent le multicast.
- **Toutes les commandes vont au coordinateur du groupe.** Envoyées à un autre membre,
  elles échouent (`500`, erreur UPnP 701).
- **Nom affiché** : les pièces du groupe, par exemple « Arc Ultra + One ».
- **Volume** : c'est le volume du groupe, comme le curseur de l'app Sonos. La logique
  est la même que pour *Volume ±* (OSD immédiat, debounce et plafond), avec trois
  différences :
  - au premier envoi d'une rafale : `SnapshotGroupVolume`. Sans lui, Sonos réutilise une
    ancienne répartition et déséquilibre les enceintes ;
  - l'envoi est relatif : `SetRelativeGroupVolume(pending_delta)`. Le `NewVolume`
    renvoyé devient `known_volume` ;
  - pas de fenêtre de 3 s : le volume est appliqué et relisible immédiatement.
- **Play / Pause** : `GetTransportInfo` frais, puis `Pause` si `PLAYING`, sinon `Play`.
- **Suivant / Précédent** : `Next` / `Previous`. Pour Précédent, même règle que pour l'API
  Spotify : si la position (`GetPositionInfo`) dépasse 3 s, `Seek` (`REL_TIME`,
  `0:00:00`), car `Previous` passe toujours au morceau précédent.
  - `Seek` fonctionne aussi quand la Sonos joue en Spotify Connect (`x-sonos-vli:`),
    vérifié le 28/11/2026. En Spotify Connect, la position et le titre peuvent valoir
    `NOT_IMPLEMENTED` (lecteur en pause, avant toute lecture) : position inconnue, donc
    `Previous`.
- **Titre** : métadonnées DIDL de `GetPositionInfo` (`dc:title`, `dc:creator`).
- **Entrée TV ou entrée ligne** (`x-sonos-htastream:`, `x-rincon-stream:`) : le volume
  fonctionne ; Play/Pause, Suivant et Précédent affichent « Action non disponible sur
  cette source ».
- **Erreurs** :
  - enceinte injoignable (timeout 2 s) : « Sonos injoignable », puis nouvelle
    découverte ;
  - erreur UPnP : « Action impossible sur cette enceinte », avec le code dans le log.

Toutes les erreurs sont écrites dans le log (§8).

## 5. OSD (retour visuel)

### Fenêtre native
- **macOS** : `NSPanel` avec :
  - `nonactivatingPanel` (ne prend pas le focus) ;
  - `ignoresMouseEvents` (laisse passer les clics) ;
  - `canJoinAllSpaces` + `fullScreenAuxiliary` (visible sur tous les bureaux et au-dessus
    des apps en plein écran) ;
  - niveau `statusBar`.
- **Windows** : fenêtre `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE |
  WS_EX_TOPMOST | WS_EX_TOOLWINDOW`, affichée en `SW_SHOWNOACTIVATE`, DPI-aware par écran.

### Affichage
- Position : centre-bas de l'**écran qui contient le curseur**, avec une marge au-dessus
  du Dock / de la barre des tâches. Pas d'affichage garanti au-dessus d'un jeu en plein
  écran exclusif.
- Durée : 1,2 s, réinitialisée à chaque action. Fondu court, désactivé si l'utilisateur a
  activé « réduire les animations ».
- Thème clair ou sombre selon l'OS.
- Contenu :
  - icône dessinée (formes vectorielles, **pas d'emoji**) ;
  - barre de volume et pourcentage, ou texte ;
  - titres tronqués à environ 40 caractères avec « … ».
- **Désactivable** dans les Réglages.

Réglages validés par le spike de l'étape 3 (macOS), à revoir lors de la passe design
(jalon D) :
- coins arrondis par une **image de masque** sur le fond flouté. Arrondir le calque
  laisse voir le rectangle de la fenêtre aux coins ;
- icône de volume : 4 symboles distincts (haut-parleur seul, puis 1, 2 ou 3 ondes),
  **alignés à gauche et non redimensionnés**, pour que le haut-parleur reste fixe. Les
  ondes inactives sont masquées, pas grisées ;
- barre de volume : deux calques Core Animation (piste et remplissage). Le remplissage
  est animé en 0,1 s à vitesse constante, à partir de sa position à l'écran, donc une
  touche maintenue donne un mouvement continu. Vérifié en filmant l'écran : 2–3 px par
  image à 60 i/s. `NSProgressIndicator` prenait du retard, et l'animateur d'AppKit
  n'animait rien ;
- la fenêtre n'est redimensionnée que si sa taille change : chaque redimensionnement
  redessine toute la bulle.

### Quand l'OSD est désactivé
Les erreurs restent visibles ailleurs :
- l'icône du tray prend une **pastille d'erreur** ;
- la première ligne du menu affiche la dernière erreur, jusqu'à la prochaine action
  réussie.

Les états « Reconnexion nécessaire » et « Hors ligne » utilisent toujours ce mécanisme,
que l'OSD soit activé ou non.

## 6. Menu du tray

```
♪ Titre – Artiste            (informatif, tronqué ~40 car.)
🔈 Nom de la cible · 45 %    (informatif : « Spotify », « Arc Ultra + One (Sonos) »…)
──────────────
⏮  Précédent                 (grisé si interdit)
⏯  Play / Pause
⏭  Suivant                   (grisé si interdit)
──────────────
Réglages…
Ouvrir le journal
SCVC x.y.z — Voir les mises à jour   (ouvre la page Releases GitHub)
Quitter
```

### Variantes de l'en-tête
- Aucun lecteur (Spotify fermé, aucune Sonos, et mode API désactivé ou sans appareil
  actif) : « Aucun lecteur trouvé ».
- Mode API, reconnexion nécessaire ou à J-7 : voir §3.
- Permission macOS manquante (Automatisation ou Réseau local) : « Autoriser SCVC… »,
  **cliquable** (ouvre la page concernée des Réglages Système).
- Erreur récente : voir §5.

### Icône
- macOS : image *template* (s'adapte au thème).
- Windows : variantes claire et sombre.

### Rafraîchissement de l'état
- Après chaque action.
- **À l'ouverture du menu**, si l'événement est disponible ; sinon le menu affiche le
  dernier état connu.
- Polling adaptatif :
  - **15 s** si `is_playing` ;
  - **60 s** en pause avec un appareil actif ;
  - **5 min** sans appareil ;
  - **suspendu** pendant la veille ou le verrouillage de session, avec un rafraîchissement
    immédiat au réveil.
- L'app Spotify locale et les coordinateurs Sonos sont relus en local aux mêmes moments
  (quelques ms par requête). La découverte SSDP n'est relancée que dans les cas prévus
  au §4 *Sonos*.

## 7. Réglages et configuration

### Fenêtre Réglages
- **Lecteurs** :
  - état de l'app Spotify locale (lancée ou non, permission Automatisation) ;
  - pilotage des Sonos du réseau local (défaut oui), avec la liste des enceintes
    trouvées. Désactivé, l'app ne lance aucune découverte, et macOS ne demande donc pas
    la permission Réseau local.
- **Mode API Spotify** (avancé, désactivé par défaut) :
  - interrupteur, avec l'avertissement du §1 ;
  - Client ID ;
  - bouton Se connecter / Se déconnecter ;
  - compte connecté et date d'expiration de l'autorisation ;
  - lien vers le guide.
- **Raccourcis** : une ligne par action. On clique sur le champ puis on appuie sur la
  combinaison.
  - Pendant la capture, **tous les raccourcis actifs sont désenregistrés**, puis
    réenregistrés après.
  - La touche est enregistrée par **code physique** (`KeyboardEvent.code`), ce qui
    fonctionne aussi en AZERTY.
  - macOS : la combinaison doit contenir **Cmd ou Ctrl**. macOS 15+ refuse les
    raccourcis avec seulement Option comme modificateur, et l'interface le dit clairement.
  - Détection des conflits entre actions ; erreur affichée si l'OS refuse
    l'enregistrement (raccourci déjà pris).
  - Bouton ✕ pour effacer, et bouton « Valeurs par défaut ».
- **Général** :
  - incrément de volume (2–50, défaut 5) ;
  - OSD activé (défaut oui) ;
  - lancement au démarrage.

Chaque modification est appliquée et sauvegardée immédiatement.

### Lancement au démarrage
- Il est **activé automatiquement après la première action réussie** (quel que soit le
  lecteur), et pas au tout premier lancement.
- macOS : seulement si l'app est dans `/Applications` ou `~/Applications`. Sinon, les
  Réglages affichent « Déplacez SCVC dans Applications pour activer le lancement au
  démarrage » (problème de translocation).
- **L'état de l'OS fait foi** (LaunchAgent sur macOS, clé `HKCU\…\Run` sur Windows). Au
  démarrage, le TOML est réconcilié avec cet état.

### Dossier de données
- macOS : `~/Library/Application Support/SCVC/`
- Windows : `%APPDATA%\SCVC\`

Il contient :
- `config.toml` ;
- `token.json` (§3, mode API uniquement) ;
- `logs/` (§8).

### `config.toml`
```toml
version = 1
volume_step = 5
osd_enabled = true
launch_at_login = true # absent tant qu'il n'est pas décidé (première action réussie)
sonos_enabled = true
sonos_hosts = []      # IP des Sonos, à saisir à la main si la découverte échoue

[spotify_api]         # mode API (§3), désactivé par défaut
enabled = false
client_id = ""
redirect_port = 8765

[shortcuts]
# Valeurs par défaut écrites au premier lancement selon l'OS
# macOS
volume_up     = "Ctrl+Alt+Cmd+Up"
volume_down   = "Ctrl+Alt+Cmd+Down"
play_pause    = "Ctrl+Alt+Cmd+Space"
next_track    = "Ctrl+Alt+Cmd+Right"
prev_track    = "Ctrl+Alt+Cmd+Left"
# Windows : "Ctrl+Alt+Shift+Up" etc.
```
- Écriture **atomique** (fichier temporaire, puis rename).
- Les clés inconnues sont ignorées ; les clés manquantes prennent la valeur par défaut.
- **TOML invalide** :
  - le fichier est renommé en `config.toml.bak-AAAAMMJJ-HHMMSS` ;
  - l'app repart des valeurs par défaut ;
  - les Réglages affichent une alerte avec le chemin de la sauvegarde.
- Les éditions manuelles sont prises en compte au prochain lancement : pas de file
  watcher en v1.
- `client_id` est aussi éditable à la main, ce qui est utile pour développer l'auth avant
  les Réglages.

## 8. Journal, distribution, désinstallation

### Journal
- Emplacement : `logs/scvc.log`.
- Rotation : 512 Ko × 3 fichiers.
- Niveau `info` par défaut.
- Il contient les requêtes Spotify (méthode, endpoint, code, durée), les actions Sonos
  (enceinte, action SOAP, code, durée) et les erreurs.
- **Jamais de token** dans le log.
- Accessible via le menu « Ouvrir le journal ».

### macOS
- `.dmg` universel, **signé ad-hoc** (`signingIdentity = "-"`), non notarisé.
  `LSUIElement` (pas d'icône dans le Dock).
- Premier lancement, à documenter dans le README :
  - macOS 15+ : lancer l'app, refuser l'avertissement, puis Réglages Système →
    Confidentialité et sécurité → **« Ouvrir quand même »** ;
  - alternative : `xattr -dr com.apple.quarantine /Applications/SCVC.app`.
  - À valider sur la version actuelle de macOS.

### Windows
- Installeur **NSIS**, **par utilisateur** (sans droits admin), non signé. Un
  avertissement SmartScreen apparaît, documenté dans le README.

### Releases
- GitHub Actions sur un tag `v*`, avec les artefacts attachés à la Release GitHub.
- Pas d'auto-update en v1 : un item du menu mène à la page Releases.

### Désinstallation
- Item « Réinitialiser et quitter » dans les Réglages : il supprime le lancement au
  démarrage, `token.json` et la config.
- Le désinstalleur NSIS fait de même. Sur macOS, la procédure est documentée.

## 9. Plan de développement

Les risques ont été traités en premier (étapes 0 à 3, faites). La suite est découpée en
**jalons**, **macOS d'abord** : chaque jalon se termine par un livrable que
l'utilisateur teste sur sa machine, puis un commit. Statut des tâches : ⏳ à faire,
🔄 en cours, ✅ fait.

### Étapes faites

0. **Spikes** (`spike/spike.py`, `spike/sonos.py`, `spike/spotify_mac.py`) — ✅ API
   Spotify sur l'app desktop macOS le 24/11/2026 ; ✅ Sonos et app Spotify locale (macOS)
   le 28/11/2026. L'app Spotify locale sous Windows est traitée au jalon C.

   | Point | Résultat (app desktop) |
   |---|---|
   | PKCE | OK avec un Client ID créé en 2026 ; `refresh_token` renvoyé ; access token valable 3600 s |
   | Redirect URI | Port fixe obligatoire (`127.0.0.1:8765`) ; le dashboard refuse l'adresse sans port |
   | Latence | `GET /me/player` ~140 ms ; commandes 55–95 ms |
   | Propagation du volume | 80–490 ms avant que le `GET` renvoie la nouvelle valeur |
   | Corps des 2xx | Volume : `204` vide. Play, pause, next, previous : `200` avec un identifiant opaque non-JSON |
   | 403 | Pause sur un lecteur déjà en pause : `Restriction violated`, `reason: UNKNOWN` |
   | `previous` | Passe toujours au morceau précédent, sans retour au début |
   | `next` | Nouveau morceau visible à 0,4 s |
   | iPhone | `supports_volume: false` (confirmé) |

   **Sonos (Arc Ultra) : non pilotable par l'API Spotify**, quel que soit le mode de
   lecture.

   | Lecture lancée depuis | Ce que renvoie l'API | Commandes |
   |---|---|---|
   | App Spotify (Connect) | Appareil actif « Arc Ultra », `is_restricted: true`, `id: null`, `supports_volume: true` ; absent de `/me/player/devices` ; titre, progression et volume lisibles | Volume, play, pause, next, previous : `403 "Restricted device"` (~50 ms) |
   | App Sonos | La Sonos est invisible. `GET /me/player` renvoie le dernier appareil Spotify (ici le MacBook) en pause, avec une progression figée | Sans objet. **Piège** : un Play relancerait la lecture sur ce dernier appareil |

   Un 2e essai lancé depuis l'app Spotify, juste après la lecture lancée depuis l'app
   Sonos, a donné la même chose que l'app Sonos : Sonos invisible. La visibilité de la
   Sonos dans l'API n'est donc pas fiable. Dans tous les cas, l'API ne permet de lancer
   aucune commande.

   **Spike Sonos en local (UPnP/SOAP, port 1400)** (`spike/sonos.py`), le 28/11/2026,
   sur une Arc Ultra et une One groupées (firmware 98.0) : **tout fonctionne**, que la
   lecture soit lancée depuis l'app Sonos ou depuis Spotify (Connect).

   | Point | Résultat |
   |---|---|
   | Découverte | SSDP (`ZonePlayer:1`), puis `device_description.xml` pour le nom de la pièce et le modèle |
   | État | `GetTransportInfo`, `GetMediaInfo`, `GetPositionInfo` : lecture ou pause, source, titre – artiste, position |
   | Source | App Sonos : `x-rincon-queue:` · Spotify Connect : `x-sonos-vli:…,spotify:…` · Membre d'un groupe : `x-rincon:<coordinateur>` |
   | Volume d'une enceinte | `SetRelativeVolume` : 12–35 ms, effet immédiat |
   | Volume du groupe | `SetRelativeGroupVolume` sur le coordinateur : 20–30 ms. **Appeler `SnapshotGroupVolume` juste avant**, sinon Sonos réutilise une ancienne répartition et déséquilibre les enceintes (observé : +5 → Arc −4, One +13). Un aller-retour +5/−5 peut décaler une enceinte de 1 % (arrondi) |
   | Play / Pause | 40–65 ms, **sur le coordinateur uniquement** : envoyé à un membre, `500` avec l'erreur UPnP 701 |
   | Suivant / Précédent | 50–130 ms sur le coordinateur ; nouveau morceau visible à ≤ 2 s. `Previous` passe toujours au morceau précédent, même comportement que l'API Spotify |
   | Permission macOS | La découverte échoue (`EHOSTUNREACH`) sans la permission **Réseau local**. Il faut `NSLocalNetworkUsageDescription` dans `Info.plist`. À vérifier : est-ce que macOS redemande la permission à chaque mise à jour d'une app signée ad-hoc ? |

   **App Spotify locale sur macOS (AppleScript, via `osascript`)**, le 28/11/2026 :
   **tout fonctionne**.

   | Point | Résultat |
   |---|---|
   | État | `player state`, `sound volume`, `player position`, titre, artiste, durée, URI du morceau : ~300 ms avec `osascript`, surtout du lancement de processus |
   | Volume | `set sound volume` : ~150 ms. **Défaut** : régler N donne N − 1 à la relecture (95 → 94, 99 → 98), sauf pour 100. Une relecture immédiate peut renvoyer une valeur intermédiaire (100 relu 98, puis 100 après 0,3 s) |
   | Play / Pause | `playpause` : ~150 ms |
   | Suivant | `next track` : ~300 ms |
   | Précédent | `previous track` : retour au début du morceau à ~6 s de lecture, morceau précédent à 1,4 s. Reproduit donc le client |
   | Retour au début | `set player position to 0` : OK |
   | Spotify Connect | Pendant une lecture sur la Sonos lancée depuis le Mac : l'app voit le morceau de la Sonos, et `set sound volume` change le volume du groupe Sonos en ~400 ms (même défaut N − 1) |
   | Permission | Aucune invite pendant le spike, lancé depuis le terminal Rex. Pour SCVC, il faut prévoir la permission Automatisation |
   | Lancement | `tell application "Spotify"` lance Spotify s'il est fermé : vérifier d'abord `application "Spotify" is running` |

   Bascule de la lecture vers un autre appareil (`PUT /me/player` avec `device_ids`) :
   acceptée (`204`) depuis une Sonos en Spotify Connect, alors que toutes les commandes
   de lecture y étaient refusées.

   **L'app desktop voit plus d'appareils que l'API.** Son sélecteur d'appareils liste,
   par découverte sur le réseau local, le groupe Sonos (« One + 1 »), deux enceintes
   Google Cast et une TV. `/me/player/devices` ne liste aucun de ces appareils, seulement
   ceux connectés au compte (le MacBook et un PC). Le mode local, qui passe par l'app,
   couvre donc ces appareils une fois choisis dans l'app.

   **AppleScript sur une enceinte Google Cast** (Google Home Mini « Bureau »,
   choisie dans l'app desktop) : volume, pause/play, suivant et précédent passent tous,
   en ~120–135 ms, et ont tous été entendus sur l'enceinte. Le défaut N − 1 du volume
   est le même, et écrire N + 1 le corrige (30 écrit → 29 relu). `previous track`
   revient au début du morceau, comme en local.

   Les appareils listés le sont aussi en local, par mDNS : `_spotify-connect._tcp` (la
   Sonos, avec `remoteName: "One + 1"` dans sa fiche `/spotifyzc?action=getInfo`) et
   `_googlecast._tcp` (2 Google Home Mini, une TV Sony BRAVIA). Mais **y envoyer la
   lecture** n'est pas faisable proprement : l'app Spotify utilise un protocole
   propriétaire (ZeroConf `addUser`, avec des identifiants chiffrés), et l'identifiant
   local n'est pas un identifiant de l'API. Le changement d'appareil reste dans l'app
   Spotify.

1. **Squelette Tauri + mesure** — ✅ fait (macOS), voir §2 *Validation de la stack* :
   - tray seul, sans Dock, single-instance, `prevent_exit` ;
   - mesure du RSS et des processus ;
   - ouverture et fermeture d'une fenêtre factice pour vérifier que la webview est
     libérée.
2. **CI** — ✅ build GitHub Actions (`.github/workflows/build.yml`, lancement manuel ou
   tag `v*`) : dmg universel et installeur NSIS, OK le 24/11/2026. La validation des
   installeurs sur machine est faite aux jalons A (macOS) et C (Windows).
3. **Spike OSD natif** — ✅ macOS le 28/11/2026 (`src-tauri/src/osd/`,
   `src-tauri/src/osd_spike.rs`) :
   - non-activation : ✅ la frappe continue dans l'app active ;
   - plein écran : non testé (configuration prévue pour : `fullScreenAuxiliary`) ;
   - multi-écran : non testé (un seul écran) ;
   - auto-répétition : macOS ne répète pas les raccourcis globaux, d'où une
     répétition logicielle (§4 *Volume ±*) ;
   - rendu : voir §5 *Affichage*.
   - Outils du spike : `cargo run -- --osd-demo` (toutes les bulles) et
     `--osd-ramp` (touche Volume + maintenue simulée, à filmer pour vérifier
     l'animation).

### Jalon A — Fondations macOS
- ⏳ **A1. Packaging macOS** : installer le dmg produit par la CI (« Run workflow »),
  passer Gatekeeper, vérifier la translocation et l'absence d'icône dans le Dock.
  *Terminé quand* la procédure exacte de premier lancement est notée au §8 et
  fonctionne sur le macOS actuel.

### Jalon B — Le cœur sur macOS
*Livrable* : SCVC, installé depuis le dmg, pilote **au quotidien** l'app Spotify et les
Sonos avec les raccourcis, réglé à la main dans `config.toml`.
- ✅ **B1. Config + journal** (§7, §8) : chargement et écriture atomique du TOML,
  valeurs par défaut par OS, TOML invalide sauvegardé puis remplacé par les valeurs par
  défaut, logs `tracing` avec rotation. *Terminé quand* les tests unitaires de la config
  passent et que l'app crée son dossier, sa config et son log au premier lancement.
  - Fait le 28/11/2026 (`config.rs`, `logging.rs`) : 20 tests (config et rotation du
    journal). Au premier lancement, l'app crée le dossier en `0700`, `config.toml` et
    `logs/scvc.log`. Un TOML invalide est sauvegardé en `.bak-…` puis remplacé.
  - Choix : `volume_step` hors de 2–50 est ramené dans l'intervalle (avertissement dans
    le log), il ne rend pas le fichier invalide. `launch_at_login` est absent du fichier
    tant que rien n'a été décidé (§7 *Lancement au démarrage*). Niveau du log réglable
    par `RUST_LOG`. Rotation du log maison (pas de crate).
  - Ajouté : l'item « Ouvrir le journal » du menu (§6). Clic à valider par
    l'utilisateur.
- 🔄 **B2. App Spotify locale, macOS** (§4 *App Spotify locale*) : `NSAppleScript` dans
  le processus, vérification que Spotify tourne (jamais de lancement), contournement du
  défaut N − 1, permission Automatisation (`NSAppleEventsUsageDescription`), erreurs.
  *Terminé quand* état, volume, play/pause, suivant et précédent marchent depuis l'app,
  en local et en Spotify Connect, avec Spotify fermé géré proprement.
  - 28/11/2026 (`src-tauri/src/spotify_mac/`, outil `cargo run -- --spotify-cli …`) :
    Apple Events directs plutôt que `NSAppleScript` (§2). 16 tests.
  - Latence dans le processus : état complet ~84 ms (5 événements), lecture du volume
    ~17 ms, écriture du volume et commandes ~16 ms (Spotify répond environ une fois par
    image). Le spike avec `osascript` mesurait 150–300 ms par commande.
  - Testé en Spotify Connect vers le groupe Sonos : volume +5/−5 (écrit 29, relu 28 :
    contournement N + 1 confirmé), play/pause, suivant, précédent.
  - App compilée localement : entitlement Apple Events présent, *hardened runtime*
    actif, description d'usage dans `Info.plist`.
  - Reste à vérifier avec l'utilisateur : lecture locale sur le Mac, Spotify fermé,
    invite Automatisation de l'app compilée (et une réponse en plus de 3 s), refus
    (`-1743`).
- 🔄 **B3. Backend Sonos** (§4 *Sonos*) : découverte SSDP, topologie des groupes, repli
  `sonos_hosts`, état, commandes au coordinateur, volume de groupe avec snapshot,
  permission Réseau local (`NSLocalNetworkUsageDescription`), `Seek` en Spotify Connect.
  *Terminé quand* les mêmes actions marchent sur le groupe Sonos de l'utilisateur, que la
  lecture vienne de l'app Sonos ou de Spotify, et que les tests de parsing passent.
  - 28/11/2026 (`src-tauri/src/sonos/`, outil `cargo run -- --sonos-cli …`) : API
    bloquante (pas de runtime async), `reqwest` sans TLS + `quick-xml`. 37 tests de
    parsing sur des réponses réelles.
  - Groupe « Arc Ultra + One » en Spotify Connect : volume ±5 (~40 ms, snapshot
    compris), play/pause (~50 ms), suivant, précédent (`Previous` à 1 s, `Seek` à 6 s).
    Découverte complète en 450–615 ms : SSDP renvoyé à 300 et 700 ms (une réponse
    perdue observée), réponses filtrées sur le type Sonos (un pont Hue répond aussi).
  - Permission Réseau local (note technique Apple TN3179) : pas d'entitlement multicast
    sur macOS, pas de `NSBonjourServices` (SSDP n'est pas Bonjour). Aucune API ne dit si
    la permission est accordée : un refus se voit à `EHOSTUNREACH`. macOS peut refuser
    avant que l'utilisateur ait répondu : relancer la découverte après ce cas (B4).
    Avec une signature ad-hoc, macOS redemandera sans doute après chaque mise à jour (à
    vérifier en B5).
  - Log : commandes en `info`, lectures (`Get*`) en `debug` pour ne pas remplir le
    journal avec le polling.
  - Reste à vérifier avec l'utilisateur : lecture lancée depuis l'app Sonos, invite
    Réseau local de l'app compilée.
- ⏳ **B4. Raccourcis + volume + cible + OSD branché** (§1 *Cible des commandes*, §4) :
  remplace `osd_spike.rs` ; raccourcis lus dans la config ; file de commandes ;
  logique de volume (debounce, plafond, fenêtre de 3 s) ; répétition logicielle ; choix
  de la cible ; OSD réel (fondu, « réduire les animations », erreurs).
  *Terminé quand* tous les raccourcis pilotent la bonne cible dans les scénarios du §1,
  et que les tests de la logique de volume et du choix de la cible passent.
- ⏳ **B5. Validation du livrable** : dmg de la CI installé ; permissions Automatisation
  et Réseau local demandées une seule fois, y compris après installation d'une nouvelle
  version signée ad-hoc ; une journée d'usage réel.

### Jalon C — Windows à parité
*Livrable* : le jalon B sur le PC Windows de l'utilisateur.
- ⏳ **C1. OSD Windows** (§5) : fenêtre en couches, DPI par écran ; raccourcis et
  répétition (l'OS répète-t-il ?).
- ⏳ **C2. App Spotify locale, Windows** : spike (SMTC, volume dans le mélangeur,
  « Précédent », Spotify Connect), puis implémentation.
- ⏳ **C3. Sonos sous Windows** : découverte et pare-feu.
- ⏳ **C4. Packaging Windows** : installeur NSIS sur une machine propre, SmartScreen,
  WebView2 ; mesure de la mémoire (§2).

### Jalon D — Design + interface
*Livrable* : l'app complète, utilisable sans toucher au TOML.
- ⏳ **D1. Passe design** : maquettes à valider avec l'utilisateur pour l'OSD final,
  l'icône du tray et sa pastille, le menu, la fenêtre Réglages et l'icône de l'app.
- ⏳ **D2. Menu du tray dynamique** (§6) : polling adaptatif, veille et réveil, pastille
  d'erreur, cible courante.
- ⏳ **D3. Fenêtre Réglages** (§7) : lecteurs, capture des raccourcis, options,
  lancement au démarrage, réinitialisation. Décider ici si les Réglages tournent dans un
  processus séparé (§2).
  - Écarté le 28/11/2026 : **GPUI** (framework UI de Zed) à la place de la webview. Il
    est encore avant la 1.0 (changements cassants fréquents), lié à Zed et peu documenté.
    Il possède sa propre boucle d'événements (`Application::run`), donc il est
    incompatible avec Tauri dans le même processus. Sa seule utilité possible serait une
    fenêtre Réglages en processus séparé, sans WebKit.

### Jalon E — Mode API Spotify
- 🔄 **E1.** Auth (§3) : PKCE, serveur de callback, `token.json` (0600 / DPAPI), refresh
  avec mutex, `invalid_grant`, expiration à 6 mois.
  - 28/11/2026 (`src-tauri/src/spotify_api/`, outil `cargo run -- --spotify-auth
    login|status|refresh|logout`) : 58 tests, dont un faux endpoint de token local
    (8 refresh concurrents → 1 requête). Vérifié à la main : serveur de callback (curl,
    écoute sur 127.0.0.1 seulement, port occupé, mauvais state, `access_denied`),
    vrai HTTPS vers `accounts.spotify.com`, resserrement des permissions et exclusion
    Time Machine de `token.json`, purge sur `invalid_grant`.
  - TLS : rustls avec aws-lc-rs (défaut de reqwest 0.13), magasin de certificats de
    l'OS. Avec ring, tout client reqwest construit avant l'installation d'un provider
    paniquait, y compris le client Sonos. Sous Windows, aws-lc-sys demande NASM : la CI
    utilise ses objets précompilés (`AWS_LC_SYS_PREBUILT_NASM`), à confirmer au
    prochain run.
  - Choix : `token.json` ne contient que `refresh_token` et `authorized_at` ; échéance =
    `authorized_at` + 6 mois calendaires (UTC, dernier jour du mois si besoin). Un
    autre 4xx du refresh met « Reconnexion nécessaire » sans purger le fichier. Après
    `invalid_grant`, le fichier est purgé : au lancement suivant, l'état est « non
    connecté ». Un mauvais `state` reçoit un 400, mais le serveur continue d'écouter
    (vieil onglet). La page « Connecté » n'est envoyée qu'après le `POST /api/token`.
  - Reste : la vraie connexion avec le compte de l'utilisateur (checklist dans le
    rapport de la session E1), la compilation Windows (DPAPI), et la validation des
    nouveaux textes d'interface (« Client ID invalide : … », « Connexion abandonnée : pas
    de réponse de Spotify en 5 min »…) lors de E3.
- ⏳ **E2.** Client API (§4) : cache d'état, table des erreurs, intégration aux règles de
  choix de la cible.
- ⏳ **E3.** Onglet « Mode API Spotify » des Réglages, avec l'avertissement du §1.

### Jalon F — Release
- ⏳ **F1. README** : installation, permissions macOS (Automatisation, Réseau local),
  Sonos, premier lancement macOS et Windows ; mode API : guide Spotify Developer, section
  Sécurité (modèle et révocation).
- ⏳ **F2.** Release v1.0.0.

### Tests unitaires
Sur la logique pure :
- machine à états de la logique de volume (debounce et plafond) ;
- clamp ;
- table des réponses HTTP ;
- choix de la cible ;
- parsing des réponses SOAP, de la topologie des groupes et des métadonnées DIDL ;
- parsing et migration de la config ;
- calcul de l'échéance du token.

## 10. Risques

- **Politique Spotify** (mode API seulement) : les règles du mode développement changent
  régulièrement (5 utilisateurs, Premium du propriétaire, expiration à 6 mois). Le
  modèle « chacun son Client ID » isole au maximum l'app, mais un changement d'API peut
  exiger un correctif rapide. Le mode local n'en dépend pas.
- **Reconnexion tous les 6 mois** (mode API) : imposée par Spotify, on ne peut que
  l'annoncer.
- **AppleScript de Spotify** : ce dictionnaire n'est pas garanti par Spotify, qui
  pourrait le modifier ou le retirer, et il a déjà un défaut connu (volume N − 1). Sur
  Windows, le pilotage local de Spotify est moins riche (volume du mélangeur).
- **Latence** : un aller-retour API prend environ 150–400 ms, tout comme une commande
  locale relayée en Spotify Connect. L'OSD optimiste la masque pour le volume, pas pour
  Play/Pause (état frais demandé avant la bascule).
- **Enceintes tierces** : `supports_volume` parfois faux, ou un `PUT` accepté sans effet.
  Le log sert à diagnostiquer.
- **Pilotage Sonos non officiel** : l'API UPnP locale n'est pas documentée par Sonos,
  qui pourrait la restreindre dans une mise à jour du firmware. Dans ce cas, les Sonos
  ne resteraient pilotables que via l'app Spotify locale en Spotify Connect.
- **Réseau local** : la découverte SSDP échoue sur les réseaux qui filtrent le multicast
  (Wi-Fi invité, VLAN, certains mesh). Repli : `sonos_hosts`. Sur macOS, un refus de la
  permission Réseau local bloque tout pilotage Sonos ; les Réglages doivent le signaler.
- **Conflits de raccourcis** avec l'OS ou d'autres apps : l'échec d'enregistrement est
  détecté et signalé.
- **Build non signé** : les étapes Gatekeeper changent selon les versions de macOS. À
  revalider à chaque version majeure.

## 11. Pistes après la v1

Rien de cette section n'entre en v1 (décision de l'utilisateur, 28/11/2026).

- **Backend Google Cast** : piloter les enceintes et TV Google Cast (Google Home Mini,
  TV Sony BRAVIA…) sans l'app Spotify de l'ordinateur ni le mode API.
  - Découverte en mDNS (`_googlecast._tcp`, déjà observée au spike de l'étape 0).
  - Protocole Cast (TLS, port 8009) : savoir quelle app tourne (Spotify) et si elle
    joue, régler le volume de l'appareil, et probablement play/pause.
  - Cas couvert : lecture lancée depuis le téléphone vers une enceinte Cast, sans app
    Spotify sur l'ordinateur. Aujourd'hui, seul le mode API le couvre.
  - Non faisable sur le même principe : les enceintes Spotify Connect « natives »
    (protocole propriétaire, identifiants chiffrés) et le téléphone.
