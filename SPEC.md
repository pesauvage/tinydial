# Tinydial — Spécification v1

**Tinydial** est une petite app de barre de menu (macOS) / zone de notification
(Windows). Elle pilote la musique (volume, lecture) via des **raccourcis clavier
globaux**.

Nom (décision de l'utilisateur, 02/12/2026) : l'app prend un **nouveau nom, sans
marque**. Elle s'appelait **SCVC** (*Spotify Connect Volume Control*), qui contient la
marque Spotify, que les règles de Spotify pour les développeurs interdisent dans le nom
d'une app (et le mode API passe par une app Spotify Developer). Nouveau nom, choisi
avec l'utilisateur en F0 (§9) : **Tinydial** (*tiny* + *dial* : la petite molette de
l'icône), écrit avec une seule majuscule ; binaire et identifiants en minuscules
(`tinydial`, `io.github.pesauvage.tinydial`). Dépôt : `github.com/pesauvage/tinydial`.
Les citations de textes passés (§9) gardent l'ancien nom.

Elle fonctionne **en local par défaut**, sans compte ni configuration :
- l'**app Spotify** de l'ordinateur (AppleScript sur macOS, contrôles média de Windows),
  y compris quand elle fait jouer un autre appareil (enceinte Spotify Connect ou Google
  Cast, TV…) ;
- les enceintes **Sonos** du réseau local (UPnP). L'API Spotify refuse de les piloter
  (§9, étape 0).

Un **mode API Spotify**, optionnel et sans garantie, couvre en plus les appareils Spotify
que l'ordinateur ne pilote pas (téléphone, enceintes Connect/Cast…). Il demande un compte
Premium et une app Spotify Developer personnelle (§3).

C'est un projet perso, open source, ultra-léger, sous licence **GPL-3.0 ou
ultérieure** (`LICENSE`, choix de l'utilisateur en F1). Ce n'est pas un produit Spotify
et il n'est pas affilié à Spotify (ni à Sonos).

## 1. Périmètre

### Plateformes
- **macOS 26 et suivants, sur puce Apple** (build `aarch64-apple-darwin` seul) et
  **Windows 10/11**.
  - Décision de l'utilisateur (03/12/2026) : plus de Mac Intel ni de macOS 13 à 25
    (avant : macOS 13+, build universel). Seul macOS 27 sur puce Apple peut être testé,
    et macOS 27 ne prend plus les Mac Intel. Réalisé en A2 (§9), après G1 : le code ne
    garde aucun chemin pour un macOS antérieur à 26.
- Linux : hors périmètre (raccourcis globaux non fiables sous Wayland).

### Langues
- **Français et anglais** dès la v1 (décision de l'utilisateur, 01/12/2026) : bulle,
  menu, messages, Réglages, installeur Windows.
- Tinydial suit la langue du système, comme les apps d'Apple : français si la langue
  préférée du système est le français, **anglais sinon**. Pas de réglage de langue dans
  Tinydial.
- Règle précise (choix de l'utilisateur, D5) : **celle d'Apple**. Au lancement, Tinydial
  parcourt les langues préférées et prend la première qu'il parle ; anglais s'il n'y en
  a aucune (allemand puis français → français ; allemand seul → anglais). Sur macOS,
  c'est la localisation préférée du bundle, celle qu'AppKit utilise pour ses propres
  textes : les textes de Tinydial et ceux d'AppKit (« Espace » / « Space ») sont toujours
  dans la même langue, et le réglage par app (Réglages Système → Général → Langue et
  région → Applications) marche. Sous Windows : les langues d'affichage de
  l'utilisateur (`GetUserPreferredUILanguages`, par la crate `windows`), dans l'ordre ;
  écrit et compilé, à vérifier sur le PC (jalon C).
- Un seul mécanisme : une table (`messages.rs`) qui donne chaque texte en français et en
  anglais côte à côte ; un texte sans l'une des deux langues ne compile pas. Le journal
  reste en anglais. Les demandes d'autorisation de macOS sont traduites par
  `InfoPlist.strings` (vérifiés contre la table par un test). La webview des Réglages
  reçoit sa langue et ses textes par la commande Tauri `texts` (§7).
- Réalisé en D5 (§9), avant D3.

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
| Couper le son (bascule, G1) | imité : `sound volume` à 0, l'ancien volume retenu | `SetGroupMute` (vraie sourdine du groupe) | imité : `PUT /me/player/volume` à 0 (E2) |
| Lecture aléatoire (bascule, G1) | `shuffling` (lecture, puis écriture) | `GetTransportSettings` puis `SetPlayMode` | `PUT /me/player/shuffle` (E2) |
| Répétition (oui/non, G1) | `repeating` (lecture, puis écriture) | `GetTransportSettings` puis `SetPlayMode` | `PUT /me/player/repeat` (E2) |
| Changer d'appareil (menu, G1) | — | — | `GET /me/player/devices` puis `PUT /me/player` (E2, E3) |

- Windows : l'app Spotify locale passe par les contrôles média de Windows (SMTC) pour
  play/pause, suivant, précédent et le titre. Le volume est celui de Spotify dans le
  mélangeur de volume de Windows. À valider en tâche C2 (§9).
- Toutes les requêtes `GET /me/player` passent `additional_types=episode` pour avoir les
  titres des podcasts.
- Hors v1 : choix manuel de la cible, regroupement des Sonos, **liker le morceau**
  (décision de l'utilisateur en G1, 03/12/2026 : seule l'API le permet, §11).
- **Ajoutés avant la v1** (décision de l'utilisateur, 03/12/2026, jalon G, §9) : couper
  le son, lecture aléatoire, répétition, changement d'appareil Spotify (G1) ; touches
  média du clavier (G2). Faisabilité par lecteur et choix de l'utilisateur : §9 G1.
  - Couper le son, lecture aléatoire et répétition : raccourcis (§7), bulle (§5), menu
    (§6), sur l'app Spotify et les Sonos dès G1 ; Windows en C, mode API en E2.
  - Changement d'appareil : **mode API seulement**, par une section du menu (§6),
    écrite avec E. Rien de visible avant.
  - Une action impossible sur le lecteur visé affiche une bulle d'erreur, et sa ligne du
    menu est grisée (choix de l'utilisateur) : §4 *Couper le son, lecture aléatoire et
    répétition*.
  - Touches média du clavier (G2) : les six, ⏯, ⏭, ⏮, Couper le son, Volume − et
    Volume + (choix de l'utilisateur, 05/12/2026). Quand Tinydial les prend et quand il
    les laisse au système : §4 *Touches média du clavier*.

### Cible des commandes
Les raccourcis pilotent **une seule cible** à la fois. Elle est choisie à chaque action,
dans cet ordre :
1. un **groupe Sonos en lecture** (`PLAYING` ou `TRANSITIONING`). S'il y en a plusieurs :
   celui piloté en dernier, sinon le premier par ordre alphabétique. Un groupe sur
   l'**entrée TV ou l'entrée ligne** ne compte en lecture que si l'app Spotify locale ne
   joue pas : l'Arc Ultra reste `PLAYING` sur l'entrée TV même télé éteinte, et volait
   la cible (décision A de l'utilisateur, 12/12/2026, essais de C ; codée en D6, les deux
   systèmes). Une source illisible ne compte pas comme une entrée. Spotify Connect n'est
   pas concerné : une Sonos en Spotify Connect garde la règle 1. Pour cela, la source d'un
   groupe en lecture est lue (~12 ms par groupe ; depuis C9, même Spotify fermé), et l'état
   de l'app quand seuls des groupes sur une entrée jouent. Vérifié sur le PC (D6) : Arc
   Ultra `PLAYING` sur l'entrée TV, télé éteinte, Spotify du PC en lecture : Volume +
   va à Spotify par la règle 2 (lecture des lecteurs en 17 ms).
   **Entrée TV sans son** (décision de l'utilisateur, 13/12/2026, C9) : un groupe sur
   l'entrée TV dont la télé n'envoie pas de son ne compte jamais en lecture, même
   Spotify en pause ou fermé, et n'est pas non plus gardé par la règle 4 (rien à
   piloter). Mettre Spotify en pause ne fait donc plus passer la cible sur l'Arc télé
   éteinte. Le son vient de `GetZoneInfo` (`HTAudioIn`, service DeviceProperties,
   ~12 ms), lu pour un groupe en lecture sur l'entrée TV ; la source d'un groupe en
   lecture est donc toujours lue. Codes non documentés par Sonos : « sans son » =
   0 et 21 (pas d'entrée), 22 (silence), relevés par la communauté Sonos, et
   33554494, relevé sur l'Arc Ultra de l'utilisateur télé éteinte (33554490 télé
   allumée avec du son). Tout autre code compte comme du son : un code inconnu ne
   prend jamais la cible à une télé qui joue. L'entrée ligne n'a pas cette lecture ;
2. sinon, l'**app Spotify locale**, si elle est en lecture ;
3. sinon (mode API), un **appareil Spotify en lecture** (`is_playing`, et non
   restreint) ;
4. sinon, la **dernière cible pilotée**, si elle existe encore. C'est ce qui permet de
   relancer avec Play un lecteur qu'on vient de mettre en pause. Même exception qu'à la
   règle 5 : si cette cible est l'app Spotify locale et qu'elle pilote maintenant une
   Sonos en Spotify Connect, la cible est la Sonos ;
5. sinon, l'**app Spotify locale**, si elle est lancée. Exception : si elle pilote en
   Spotify Connect un groupe Sonos en pause (source `x-sonos-vli:` Spotify et même
   morceau), c'est ce **groupe Sonos** qui est la cible, en UPnP : même appareil,
   volume de groupe équilibré et plus rapide (décision du 28/11/2026). « Même
   morceau » : même URI Spotify (`id of current track` côté app, `<res>` de la DIDL
   de `GetPositionInfo` côté Sonos), sinon même titre et même artiste. Un groupe arrêté
   compte comme en pause ;
6. sinon (mode API), l'**appareil Spotify actif**, s'il n'est pas restreint ;
7. sinon, un **groupe Sonos en pause ou arrêté** qui a une source (le premier par ordre
   alphabétique). « Arrêté » compte aussi, car une radio Sonos s'arrête au lieu de se
   mettre en pause. L'entrée TV et l'entrée ligne ne comptent pas comme une source
   (décisions du 28/11/2026) ;
8. sinon : « Aucun lecteur trouvé ».

La dernière cible pilotée est gardée en mémoire seulement. Le menu du tray affiche la
cible courante (§6).

Quand l'app Spotify de l'ordinateur joue sur une Sonos en Spotify Connect, les deux sont
« en lecture » : la règle 1 choisit la Sonos, car l'UPnP est plus rapide (~20 ms contre
~400 ms).

**Tinydial ne lance jamais Spotify.** Avant tout Apple Event, l'app vérifie que Spotify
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
  - le crate `auto-launch` pour le lancement au démarrage : `SMAppService` sur macOS
    (l'app elle-même comme élément d'ouverture), clé `Run` de HKCU sous Windows (D3) ;
  - `tauri-plugin-single-instance` pour empêcher deux instances.
- macOS : `minimumSystemVersion` à **26.0** dans `tauri.conf.json`. Tauri en fait le
  `LSMinimumSystemVersion` de l'`Info.plist` et le `MACOSX_DEPLOYMENT_TARGET` de la
  compilation (le binaire porte `minos 26.0`) : un macOS plus ancien refuse de lancer
  l'app. Une seule cible, `aarch64-apple-darwin` (A2).
- Les raccourcis sont **enregistrés auprès de l'OS** (`RegisterEventHotKey` sur macOS,
  `RegisterHotKey` sur Windows). Ils ne demandent **aucun hook clavier**, donc aucune
  permission Accessibilité ou Surveillance des saisies.
- **Touches média du clavier** (G2, §4) : sur macOS, un event tap actif au niveau de la
  session (`CGEventTapCreate`, `kCGSessionEventTap`, `NX_SYSDEFINED` seulement), qui
  demande la permission **Accessibilité** (liste renommée « Contrôle de l'appareil et
  accès aux données » dans macOS 27, *Device Control and Data Access*). Il n'existe que
  si le réglage est activé
  (désactivé par défaut, §7) et la permission accordée : sans réglage activé, Tinydial
  ne demande toujours aucune permission de ce type. La permission est lue auprès de
  WindowServer (un tap qui ne reçoit rien, créé puis détruit), pas par
  `AXIsProcessTrusted`, qui garde sa réponse (§9 G2). Windows (C) : `WH_KEYBOARD_LL`, sans
  permission.
- `reqwest` (rustls, **timeout de 5 s** par requête), `serde` + `toml`, `tracing` pour les
  logs.
- **Mises à jour** (G3) : `tauri-plugin-updater` 2.x, sans ses features par défaut
  (qui prennent rustls avec *ring*). TLS : rustls avec **aws-lc-rs** et les certificats
  du système (`rustls-platform-verifier`), par la feature `rustls` de `reqwest` : la
  pile du mode API (E1), partagée. Binaire release +1,5 Mo (4,9 → 6,4 Mo ; +0,8 Mo
  compressé). Windows depuis C6, même pile (installeur 1,7 → 2,2 Mo). Depuis le Mac,
  aws-lc-sys (du C) ne se compile pour Windows qu'avec `cargo xwin check` (en-têtes du
  SDK de Microsoft) ; le simple `cargo check --target` échoue (CLAUDE.md).
- **App Spotify locale** :
  - macOS : **Apple Events envoyés directement** depuis le processus
    (`NSAppleEventDescriptor sendEventWithOptions:timeout:error:`, codes tirés de
    `Spotify.sdef`), adressés au PID de Spotify, timeout de 3 s, appels sérialisés. Ni
    `osascript` (~100 ms de lancement de processus par commande), ni `NSAppleScript` :
    hors du thread principal, il échouait (erreurs -1708/-1751 en concurrence, timeouts
    ou réponses en retard de 0,5–1 s), et sur le thread principal il bloquerait l'OSD
    (B2, 28/11/2026). Il faut la permission **Automatisation** (« Tinydial souhaite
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
  - macOS : `NSPanel` via `objc2`, fond `NSGlassEffectView` (Liquid Glass) ;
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
- Option tranchée en D3 (choix de l'utilisateur, 02/12/2026) : les Réglages s'ouvrent
  **dans l'app**, pas dans un processus séparé (`tinydial --settings`). Le processus séparé
  gardait l'app sans WebKit, mais demandait de recharger la config et de suspendre les
  raccourcis d'un processus à l'autre pendant la capture.
- Mesure D3 (build release, macOS 27.2, 02/12/2026), même méthode :

  | Situation | RAM réelle |
  |---|---|
  | Repos, Réglages jamais ouverts | **20 Mo**, comme la branche `dev` sans D3 mesurée dans les mêmes conditions (30 s après le lancement) ; la hausse depuis 14 Mo vient de D1, D2 et D4 |
  | Réglages ouverts | ~86 Mo (app 34 + WebKit GPU 27, WebContent 18, Networking 6,5) |
  | 3 s après fermeture | ~64 Mo (app 33 + GPU 25 + Networking 6,4) |
  | 2 min après fermeture | **~39 Mo** (app 33 + Networking 6,4) |

  Le surcoût reste d'environ 19 Mo, seulement après une première ouverture.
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
  Exemple suggéré : « Tinydial perso ».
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
`Released`, sans aucune répétition de l'OS. Tinydial répète donc lui-même :
- uniquement pour Volume + et Volume − ;
- délai et cadence de répétition de l'utilisateur (`NSEvent.keyRepeatDelay` et
  `keyRepeatInterval` ; mesuré : 500 ms puis ~87 ms), **jamais plus vite que la cadence
  par défaut du Mac (12 par seconde, 83 ms)**, sur les deux systèmes (décision de
  l'utilisateur, C1 sur le PC, 08/12/2026 : les 30 par seconde de Windows étaient trop
  rapides pour le volume ; « un comportement identique » sur Mac et PC). Les répétitions
  sont calées sur l'heure prévue, et non sur l'heure réelle du minuteur : le minuteur
  de Windows, arrondi au tick de 15,6 ms, garde ainsi la cadence moyenne (sans cela,
  33 ms devenaient 47 ms) ; un minuteur en retard ne rattrape pas en rafale ;
- arrêt au `Released`, ou dès qu'un modificateur du raccourci est relâché (macOS ne
  signale pas ce relâchement : vérifié à chaque répétition via
  `NSEvent.modifierFlags`), avec un arrêt de sécurité après 10 s ;
- si l'OS répète lui-même (Windows, à vérifier), les `Pressed` répétés sont ignorés
  pendant que notre répétition tourne.
- Windows (C1, écrit et compilé, non testé) : le plugin enregistre les raccourcis avec
  `MOD_NOREPEAT` (un seul `Pressed`) et détecte le relâchement en lisant la touche toutes
  les 50 ms. Délai et cadence : « Délai de répétition » et « Vitesse de répétition » du
  clavier (`SPI_GETKEYBOARDDELAY`, 250 ms à 1 s ; `SPI_GETKEYBOARDSPEED`, ~2,5 à 30 par
  seconde ; par défaut 500 ms puis ~33 ms, soit une cadence ~2,6 fois celle du Mac),
  relus à chaque appui ; modificateurs lus par `GetAsyncKeyState`.
  - Testé sur le PC (C1, 08/12/2026) : avec le plafond, 500 ms puis un pas toutes les
    84 ms en moyenne (76 à 95 ms), arrêt net au relâchement ✅.
  - **Défaut** : quand la fenêtre au premier plan appartient à une app lancée **en
    administrateur** (vu avec ATK HUB), Windows cache l'état du clavier à Tinydial
    (UIPI) : `GetAsyncKeyState` donne 0 pour toutes les touches, le plugin envoie
    `Released` aussitôt, et la touche maintenue ne fait qu'**un pas**. Le raccourci
    lui-même marche. Décision de l'utilisateur : corriger après les gestes du PC, en
    laissant Windows répéter le raccourci (sans `MOD_NOREPEAT`), ce qui vaut pour toute
    app administrateur.
  - **Molette** (C10, 27/12/2026) : une molette sans crans programmée en F23 / F24
    envoie des frappes de 8 ms, espacées de 16 à 32 ms. Entre deux lectures de la
    touche (toutes les 50 ms), elle paraît encore enfoncée, et ses frappes suivantes
    étaient jetées comme des répétitions : **2 pas reçus sur 13** en tournant vite.
    Windows ne répète une touche qu'après le délai du clavier (250 ms au plus court) :
    un `WM_HOTKEY` reçu moins de **200 ms** après le dernier appui transmis est donc un
    nouvel appui, transmis comme un relâchement puis un appui (`global-hotkey` patché,
    `vendor/global-hotkey/src/press.rs`).

### App Spotify locale
Validé sur macOS par le spike (§9, étape 0). Windows : à valider en tâche C2 (§9).

- **Détection** : Spotify doit être lancé (macOS : `NSRunningApplication`,
  `com.spotify.client` ; Windows : session SMTC de Spotify). Tinydial ne lance jamais
  Spotify.
- **État** : `player state`, `sound volume`, `player position`, ainsi que le titre et
  l'artiste de `current track`.
- **Volume** : logique *Volume ±*, avec `sound volume`.
  - **Défaut de Spotify** : `set sound volume to N` donne N − 1 à la relecture (sauf
    pour 100). Tinydial écrit donc N + 1, plafonné à 100 (une cible de 99 se relit donc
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
- **Permission Automatisation** : demandée dès le lancement de Tinydial si Spotify tourne
  (lecture de l'état pour l'en-tête du menu), et non au premier raccourci : une réponse
  de plus de 3 s ferait échouer cette première action (décision du 28/11/2026).
- **Erreurs** :
  - permission Automatisation refusée (erreur `-1743`) : « Tinydial n'est pas autorisé
    à piloter Spotify : voir son menu » (§5) ;
  - Spotify fermé entre le choix de la cible et l'envoi de la commande : « Spotify
    n'est pas lancé » ;
  - autre échec : « Spotify ne répond pas », avec le détail dans le log.
- **Windows** : SMTC pour play/pause, suivant, précédent et le titre. Le volume est
  celui de Spotify dans le mélangeur de Windows (`ISimpleAudioVolume`), distinct du
  curseur interne de Spotify. À vérifier : le comportement de « Précédent » et le cas
  Spotify Connect.
  - Écrit et compilé en C2 (`spotify_win/`), non testé sur un PC :
    - Spotify « lancé » = une session SMTC dont l'id d'app contient « Spotify »
      (`Spotify.exe`, ou l'app du Microsoft Store) ; le lecteur web d'un navigateur n'en
      est pas une ;
    - état : `PlaybackStatus` (`Changing` compte comme lecture, `Opened` comme pause) ;
      titre et artiste : `TryGetMediaPropertiesAsync` ; position : la timeline de SMTC,
      avancée du temps écoulé depuis sa mise à jour pendant la lecture ;
    - pas d'URI Spotify : l'exception « même morceau » des règles 4 et 5 (§1) compare
      titre et artiste ;
    - volume : toutes les sessions audio des processus `Spotify.exe`, sur toutes les
      sorties actives ; lecture sur la session qui joue (sinon la première), écriture sur
      toutes. Écrit tel quel (le défaut N − 1 est celui de l'AppleScript) ;
    - chaque appel à Windows est borné à 3 s, sérialisé, journalisé avec sa durée ;
    - erreurs : pas de session SMTC → « Spotify n'est pas lancé » ; le reste (dont
      l'absence de session dans le mélangeur) → « Spotify ne répond pas », détail dans le
      log ;
    - outil `cargo run -- --spotify-cli …`, commun au Mac et à Windows.
  - À vérifier sur le PC : « Précédent », la session SMTC en Spotify Connect, Spotify
    ouvert sans rien avoir joué, Spotify fermé, le volume du mélangeur quand Spotify
    joue sur un autre appareil.

### Couper le son, lecture aléatoire et répétition
Choix de l'utilisateur en G1 (03/12/2026). Trois actions à bascule, sans raccourci par
défaut (§7).

**Couper le son** :
- Le raccourci coupe le son, puis le rétablit.
- **Sonos** : vraie sourdine du groupe, sur le coordinateur (`GroupRenderingControl`,
  `GetGroupMute` puis `SetGroupMute`). Le volume du groupe est gardé.
- **App Spotify** : elle n'a pas de sourdine (`Spotify.sdef`). Tinydial l'imite comme le
  bouton haut-parleur de l'app : volume à 0, et le volume d'avant est retenu, en
  mémoire seulement, pour chaque cible. Le son est coupé quand le volume vaut 0. Le
  rétablir remet le volume retenu ; sans volume retenu (Tinydial relancé, volume mis à 0
  ailleurs), **30 %**. En Spotify Connect, l'appareil passe à 0. Le volume retenu est
  oublié dès qu'une lecture du volume donne plus que 0.
- **Volume ± pendant la sourdine** rétablit le son, en partant de l'ancien volume (comme
  les touches du Mac) : Sonos, `SetGroupMute(0)` avant la première écriture de la
  rafale ; app Spotify, l'écriture part du volume retenu (45 + 5 = 50, et non 0 + 5).
  Le curseur du menu (§6) fait de même.
- Windows (C) : sourdine de la session de Spotify dans le mélangeur
  (`ISimpleAudioVolume::SetMute`), vraie sourdine. Mode API (E2) : imitée comme l'app
  (`PUT /me/player/volume`), impossible si `supports_volume` est faux.

**Lecture aléatoire** et **répétition** :
- Bascule oui/non. La répétition est celle de la playlist ou de l'album ; **pas de
  « répéter le titre »** (l'app Spotify du Mac ne le connaît pas, choix de
  l'utilisateur : même comportement partout). Si un lecteur répète un titre (réglé
  ailleurs), le raccourci désactive la répétition.
- **App Spotify** : propriétés `shuffling` (`pShu`) et `repeating` (`pRep`), lues puis
  écrites (~100 ms). La « lecture aléatoire intelligente » (Smart Shuffle) n'y apparaît
  pas. **Retard de relecture** (mesuré en G1) : après une écriture, Spotify relit
  l'ancienne valeur pendant 120 à 250 ms, parfois plus de 300 ms. La valeur écrite fait
  donc foi **2 s** : un second appui dans ce délai part d'elle sans relire, et le
  rafraîchissement du menu la montre.
- **Sonos** : `GetTransportSettings` donne le `PlayMode`, `SetPlayMode` l'écrit. Les
  deux réglages sont dans le même mode : `NORMAL`, `REPEAT_ALL`, `REPEAT_ONE`,
  `SHUFFLE_NOREPEAT`, `SHUFFLE` (aléatoire + répéter tout), `SHUFFLE_REPEAT_ONE`. Une
  bascule ne change que sa moitié. Refusé sur l'entrée TV ou ligne (pas d'envoi). Une
  radio refuse `SetPlayMode` (erreur UPnP 712, vérifié le 05/12/2026 sur Sonos Radio) :
  même bulle ; le journal dit « SetPlayMode refused (UPnP 712) on a Stream source ».
  **Pas de grisé d'avance sur une radio** (choix de l'utilisateur, 07/12/2026) : rien ne
  le dit avant l'appui (`GetCurrentTransportActions` ne parle pas des modes), et deviner
  d'après l'URI serait fragile ; le refus à l'appui suffit.
- **Sonos en Spotify Connect** (vérifié le 05/12/2026) : pas de 712. `SetPlayMode` est
  accepté et relayé à Spotify, avec un retard variable, mais `GetTransportSettings`
  relit toujours `NORMAL` : une bascule activait donc toujours le réglage. Choix de
  l'utilisateur (05/12/2026) : quand l'app Spotify du Mac pilote le groupe (même morceau,
  comme l'exception « même appareil » du §1), Tinydial lit et écrit le réglage dans
  l'app (`shuffling`, `repeating`), qui connaît l'état réel. Sinon (Connect piloté
  depuis un téléphone, app fermée), refus « Action non disponible sur cette source » et
  lignes grisées. Windows (C) : à revoir avec SMTC.
- **Lecture automatique de Spotify** (morceaux proposés après la fin d'un album ou
  d'une playlist, vu le 05/12/2026) : Spotify ignore l'aléatoire et la répétition, par
  l'app comme par le relais d'une Sonos ; l'app répond pourtant « ok » à `set
  shuffling`, et la bulle dit « Aléatoire : oui » à tort. **Limite connue, sans
  correction** (choix de l'utilisateur, 07/12/2026) : une relecture après ~1 s la
  verrait, au prix d'un délai sur chaque bascule. README, *Known limitations*.
- Windows (C) : SMTC, `TryChangeShuffleActiveAsync` et `TryChangeAutoRepeatModeAsync`
  (`List` ou `None`), état dans `GetPlaybackInfo()` (`IsShuffleActive`,
  `AutoRepeatMode`, et `Controls.IsShuffleEnabled` / `IsRepeatEnabled` pour savoir si
  Spotify les accepte). Mode API (E2) : `PUT /me/player/shuffle?state=`,
  `PUT /me/player/repeat?state=context|off`, état dans `shuffle_state` et
  `repeat_state`, refus dans `actions.disallows` (`toggling_shuffle`,
  `toggling_repeat_context`).

**Action impossible** sur le lecteur visé (choix de l'utilisateur) : la bulle d'erreur
le dit, et la ligne du menu est grisée quand Tinydial le sait d'avance. Sonos sur
l'entrée TV ou ligne : « Action non disponible sur cette source », comme pour
Play/Pause. Un refus de `SetPlayMode` donne le même message. Sonos en Spotify Connect
que l'app du Mac ne pilote pas : même message, « Lecture aléatoire » et « Répétition »
grisées (le reste du menu reste actif).

**État** : le rafraîchissement du §6 lit aussi la sourdine, la lecture aléatoire et la
répétition de la cible (Sonos : `GetGroupMute`, `GetTransportSettings`, ou l'app en
Spotify Connect ; app : volume, `shuffling`, `repeating`), pour les coches du menu.

### Touches média du clavier (G2)
Les six touches (§1) : ⏯, ⏭, ⏮, Couper le son, Volume −, Volume +. Faisabilité et
essais : §9 G2.

**Quand Tinydial les prend** (choix de l'utilisateur, 05/12/2026) : les touches pilotent
ce qui joue. Tinydial ne prend une touche que si la musique sort d'ailleurs que du Mac ;
sinon la touche va au système, qui fait comme d'habitude.

| Situation | ⏯ ⏭ ⏮ | Volume ±, Couper le son |
|---|---|---|
| La cible (§1) est en lecture hors du Mac : un groupe Sonos, l'app Spotify en Spotify Connect, un appareil du mode API | Tinydial | Tinydial |
| L'app Spotify joue sur le Mac | système (il les envoie à Spotify) | système (volume du Mac) |
| Rien ne joue | système, sauf ⏯ juste après une pause faite par Tinydial (ci-dessous) | système |
| Aucun lecteur (règle 8) | système | système |

- **Exception de ⏯** : après une pause faite par Tinydial (touche média, raccourci ou
  menu) sur un groupe Sonos ou un appareil du mode API, le ⏯ suivant relance ce
  lecteur, tant que rien d'autre ne s'est mis à jouer : ni un lecteur de Tinydial, ni
  une autre app sur le Mac au moment de l'appui (Core Audio ; dans ce cas ⏯ va au
  système, et l'exception prend fin). Une pause de l'app Spotify ne compte pas : elle
  joue peut-être sur le Mac, et macOS lui envoie déjà ⏯.
- **Aucun lecteur** : la touche va au système, **sans bulle** de Tinydial (choix de
  l'utilisateur, 05/12/2026). Hors de chez soi, Spotify fermé, Volume + règle le Mac.
- **État frais** : la décision se prend à l'appui, avec l'état des lecteurs. S'il date de
  plus de 2 s, Tinydial le relit avant de décider (la touche attend au plus ~150 ms ;
  au-delà, l'état connu décide). Sans cela, une Sonos lancée depuis le téléphone ne
  serait vue qu'au poll suivant (§6, 15 à 60 s). L'action part ensuite vers la cible de
  cette lecture, sans relire les lecteurs une seconde fois (essai du 05/12/2026 : la
  double lecture, plus la lecture du titre placée devant la commande, retardait ⏯ de
  plus d'une seconde avec une Sonos lente).
- **Spotify en Connect** : l'app Spotify est en lecture, mais ne sort pas de son sur le
  Mac (Core Audio, `kAudioProcessPropertyIsRunningOutput`, sans permission). Vérifié
  pour la lecture sur le Mac, pas encore en Connect. Si la détection échoue, ce cas se
  comporte comme « l'app Spotify joue sur le Mac ».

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

### API Spotify : changement d'appareil (G1, à écrire en E2 et E3)
Choix de l'utilisateur en G1 (03/12/2026) : une section « Lire sur » du menu (§6), comme
la section « Sortie » du menu Son de macOS. Mode API connecté seulement ; pas de
raccourci.
- Liste : `GET /me/player/devices`, lue avec l'état du menu (à son ouverture). Elle ne
  contient que les appareils du compte (Mac, PC, téléphone, enceintes connectées au
  compte) : ni les Sonos ni les Google Cast que l'app Spotify trouve sur le réseau local
  (§9, étape 0). Les appareils `is_restricted` n'y figurent pas.
- Clic : `PUT /me/player` avec `{"device_ids": ["<id>"]}` (un seul identifiant, sinon
  `400`), sans `play` : la lecture garde son état (lecture ou pause). Scope
  `user-modify-playback-state`, déjà demandé. Puis lecture de l'état (~400 ms) ; la
  bulle n'affiche rien de plus que l'erreur éventuelle.
- Erreurs : table *Réponses HTTP* ci-dessous.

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
    changement de réseau, et quand une enceinte connue ne répond plus. Pendant la veille,
    rien ne part : le réveil relance la découverte (§6 *Rafraîchissement de l'état*) ;
  - une découverte qui ne trouve **aucune enceinte** est relancée après 5, 15 puis 60 s,
    puis plus avant le prochain déclencheur (décision de l'utilisateur, 29/11/2026, après
    le test B5 : l'invite du coupe-feu, encore ouverte, avait bloqué les réponses). Cela
    ne vaut que sans enceinte connue : avec des groupes connus, une recherche sans
    réponse est un échec, relancé chaque minute (B4e). Au plus 3 essais par
    déclencheur ;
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
    `Previous`. Une session qui a déjà joué garde en pause titre, position et URI du
    morceau (`x-sonos-spotify:spotify:track:…` dans le `<res>` de la DIDL).
    `GetMediaInfo` ne donne qu'un identifiant de session (`x-sonos-vli:…`).
  - Une **radio** (Sonos Radio, vu le 05/12/2026) n'a ni `Seek` ni `Previous` :
    erreur UPnP 701 (`GetCurrentTransportActions` : `Set, Stop, Pause, Play, Next`).
    Sur une source de flux (`Source::Stream`), cette 701 donne « Action non disponible
    sur cette source », comme l'entrée TV (choix de l'utilisateur, 07/12/2026) ; le
    journal dit « Seek refused (UPnP 701) on a Stream source ». Sur les autres sources,
    une 701 reste une erreur UPnP (c'est ce que répond un ancien coordinateur).
- **Titre** : métadonnées DIDL de `GetPositionInfo` (`dc:title`, `dc:creator`).
- **Entrée TV ou entrée ligne** (`x-sonos-htastream:`, `x-rincon-stream:`) : le volume
  fonctionne ; Play/Pause, Suivant et Précédent affichent « Action non disponible sur
  cette source ».
- **Windows** (C3) : aucune règle de pare-feu, ni dans l'installeur (il faudrait les
  droits admin, contraires à l'installation par utilisateur du §8) ni au lancement
  (décision de l'utilisateur, 30/11/2026). Par défaut, le pare-feu de Windows laisse
  entrer pendant 3 s les réponses directes à une recherche multicast, et les Sonos
  répondent en moins de 1 s. À vérifier sur le PC : invite ou non au premier lancement.
  La recherche ignore les erreurs de lecture bénignes de Winsock (`WSAECONNRESET` dû à
  un ICMP, `WSAEMSGSIZE`) ; tampon de 8 Ko.
- **Erreurs** :
  - enceinte injoignable (timeout 2 s) : « Sonos injoignable », puis nouvelle
    découverte ;
  - erreur UPnP : « Action impossible sur cette enceinte », avec le code dans le log ;
    sauf les refus de la source (712 de `SetPlayMode`, 701 de `Seek` et `Previous` sur
    une radio) : « Action non disponible sur cette source ».

Toutes les erreurs sont écrites dans le log (§8).

## 5. OSD (retour visuel)

### Fenêtre native
- **macOS** : `NSPanel` avec :
  - `nonactivatingPanel` (ne prend pas le focus) ;
  - `ignoresMouseEvents` (laisse passer les clics) ;
  - `canJoinAllSpaces` + `fullScreenAuxiliary` (visible sur tous les bureaux et au-dessus
    des apps en plein écran) ;
  - niveau `statusBar` ;
  - fond : **`NSGlassEffectView`** (verre Liquid Glass, style `.regular`), avec
    `cornerRadius` égal à la moitié de la hauteur (26 pt sur 3 lignes) et le contenu
    dans `contentView`. Le repli des macOS 13 à 15 (`NSVisualEffectView` arrondi par une
    image de masque) est retiré en A2 ;
  - **transparence : celle du système**, sans réglage propre à Tinydial. La bulle suit
    Réglages Système → Apparence → « Liquid Glass » (choix Transparent ou Teinté sur
    macOS 26, curseur de transparent à teinté sur macOS 27), ainsi que « Réduire la
    transparence » et « Augmenter le contraste ». Tinydial ne lit pas ces réglages (aucune
    API publique documentée pour le niveau du curseur), ne fixe pas de `tintColor` (macOS
    27 a changé la façon dont la teinte est composée) et ne dessine pas de fond par-dessus
    le verre. **Vérifié à l'écran (D4, macOS 27.2)** : le style `.regular` suit tout
    seul le curseur (tout à gauche, tout à droite), « Réduire la transparence » et
    « Augmenter le contraste », exactement comme un menu système, et en direct (sans
    réaffichage).
- **Windows** : fenêtre `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE |
  WS_EX_TOPMOST | WS_EX_TOOLWINDOW`, affichée en `SW_SHOWNOACTIVATE`, DPI-aware par écran.
  Style Fluent : coins de 8 px, fond presque opaque (le flou acrylique n'est
  probablement pas possible sur une fenêtre en couches : à vérifier en C1).
  - Écrit et compilé en C1 (`osd/windows.rs`), non testé sur un PC : la bulle est
    dessinée pixel par pixel (Direct2D et DirectWrite dans un bitmap, posé par
    `UpdateLayeredWindow` avec son alpha), à la mise à l'échelle de l'écran du curseur
    (le processus est « per monitor v2 », réglé par Tauri) ;
  - couleurs des maquettes D1 : fond clair 249/249/249 à 96 % ou sombre 44/44/44 à
    97 %, filet de 1 px (et filet intérieur blanc à 7 % en sombre), ombre `0 8px 16px`
    à 14 % (clair) ou 30 % (sombre), calculée en Rust et coupée sous la bulle, texte
    noir à 85 % / 50 % ou blanc à 92 % / 58 %, orange des erreurs `#FF9500` /
    `#FF9F0A` ;
  - clair ou sombre selon « Choisir votre mode Windows » (`SystemUsesLightTheme`, le
    thème de la barre des tâches et des menus volants, pas celui des apps), relu à
    chaque affichage ; accent de Windows (`UISettings`) dans ses nuances Fluent :
    « Dark 1 » sur fond clair, « Light 2 » sur fond sombre ; « Contraste élevé » :
    couleurs du système, fond opaque, sans ombre ;
  - polices : Segoe UI Variable Text (Segoe UI sous Windows 10) ; icônes Segoe Fluent
    Icons (Segoe MDL2 Assets sous Windows 10, mêmes codes) ; texte en niveaux de gris
    (ClearType ne marche pas sur un fond transparent) ;
  - les animations sont calculées depuis le temps écoulé et avancées par un minuteur
    du fil principal (~64 images/s), seulement quand quelque chose bouge ;
  - **flou acrylique** : l'utilisateur a choisi (30/11/2026) de faire essayer le vrai
    acrylique de Windows sur le PC. Outil `--osd-acrylic-spike` : fond système de DWM
    (`DWMSBT_TRANSIENTWINDOW`) sur une fenêtre en couches et sur une fenêtre simple, et
    acrylique non documenté (`SetWindowCompositionAttribute`). En attendant, fond
    presque opaque.

### Affichage
- Position, sur l'**écran où le système affiche sa propre bulle de volume** (décision de
  l'utilisateur, 08/12/2026, tâche D6 ; jusque-là, l'écran qui contient le curseur) :
  - macOS : l'écran de la **fenêtre active**, comme la bulle de volume de macOS (vu par
    l'utilisateur avec deux écrans), et non celui de la souris. C'est
    `NSScreen.mainScreen` : l'écran de la fenêtre qui reçoit le clavier, quelle que
    soit l'app, lu à chaque bulle ; Tinydial, app « accessoire » jamais active, le lit
    quand même à jour. Sans fenêtre active (Bureau, Finder sans fenêtre) : l'écran du
    dernier clic, où macOS met aussi sa bulle. Vérifié en D6 (12/12/2026, deux écrans) ;
    `CGWindowListCopyWindowInfo` (fenêtre au premier plan) ne dit rien sans fenêtre ;
    l'écran de la barre des menus active n'a pas d'API publique et n'a pas été comparé ;
  - Windows : l'**écran principal**, où Windows 11 affiche toujours sa bulle de volume,
    quels que soient la souris et la fenêtre active (relevé en C, 08/12/2026, deux
    écrans) ;
- Place sur cet écran :
  - macOS : **en haut au centre**, 6 pt sous l'encoche (`NSScreen.safeAreaInsets`), ou
    6 pt sous la barre des menus sur un écran sans encoche. Une bulle détachée, jamais
    collée à l'encoche ;
  - Windows : en bas au centre, 12 px au-dessus de la barre des tâches (zone de travail),
    là où Windows 11 affiche son propre volume ; centrée sur la zone de travail, donc
    au-dessus d'une barre des tâches à gauche ou à droite (Windows 10) aussi ;
  - pas d'affichage garanti au-dessus d'un jeu en plein écran exclusif.
- Taille :
  - **largeur fixe, la même pour toutes les bulles** : 280 pt par défaut, réglable de
    260 à 400 pt (§7). La bulle ne s'élargit jamais ;
  - hauteur : 44 pt sur une ligne, 56 pt sur deux (capsule), 72 pt pour une erreur sur
    3 lignes (coins de 26 pt). Windows : 48, 60 et 78 px.
- Thème clair ou sombre selon l'OS. Couleurs du système uniquement : `labelColor` et
  `secondaryLabelColor`, barre de volume en `controlAccentColor` (relue à chaque
  affichage ; accent de Windows), erreurs en `systemOrange`.
- Contenu (icônes SF Symbols sur Mac, Segoe Fluent Icons sous Windows ; **pas d'emoji**) :
  - volume : icône, barre et pourcentage. Avec l'option « Afficher le nom du lecteur »
    (§7), le nom du lecteur au-dessus de la barre, avec le même libellé que la ligne du
    lecteur dans le menu (§6) ;
  - Lecture, Pause, Début du morceau : icône et texte ;
  - couper le son, lecture aléatoire, répétition (G1, choix de l'utilisateur : icône et
    texte court) : « Son coupé » (`speaker.slash.fill`), « Aléatoire : oui » /
    « Aléatoire : non » (`shuffle`), « Répétition : oui » / « Répétition : non »
    (`repeat`). Au retour du son, la bulle de volume, au volume rétabli ;
  - Suivant, Précédent : **deux lignes**, le titre (SF Pro 13 pt semibold) puis
    l'artiste (12 pt regular, gris secondaire). Windows : Segoe UI Variable 14 px ;
  - erreur : icône d'alerte orange et texte sur **3 lignes au plus** (coupé avec « … »
    au-delà). Les messages sont **courts** : chacun tient en 2 lignes à 280 pt, et en
    3 lignes au plus à la largeur minimale de 260 pt, **dans les deux langues**. Le détail (où agir) va dans la
    ligne du menu (§6) et dans le log. Le message de permission Automatisation devient
    « Tinydial n'est pas autorisé à piloter Spotify : voir son menu » / « Tinydial isn't
    allowed to control Spotify. See its menu. » (reformulé en F0 : avec le nouveau nom,
    l'ancienne tournure dépassait 64 caractères ; choix de l'utilisateur) ; la ligne du
    menu « Autoriser le pilotage de Spotify… » ouvre la bonne page des Réglages
    Système. Un test unitaire borne la longueur des messages de la bulle.
- **Défilement** d'une ligne trop longue (titre, artiste, nom du lecteur), au lieu de
  couper le texte :
  - seulement si la ligne déborde, et une seule fois : pause de 1 s, défilement à
    vitesse constante (35 pt/s par défaut, réglable de 20 à 60 pt/s, §7), pause de 1 s
    sur la fin ;
  - si un passage dépasse 5 s, la vitesse augmente pour tenir en 5 s ;
  - titre et artiste défilent ensemble, à la même vitesse ; le plus court attend l'autre ;
  - fondu de 12 pt du côté où le texte est coupé ;
  - un nouveau titre relance le défilement, un nouveau volume non ;
  - les erreurs ne défilent jamais : elles passent à la ligne.
- Durée, réinitialisée à chaque action :
  - volume, Lecture, Pause, Début du morceau, son coupé, aléatoire, répétition : 1,2 s ;
  - titre : 3 s, prolongée le temps du défilement (7 s au plus) ;
  - erreur : 3 s ;
  - comme dans la maquette, toute bulle dont une ligne défile reste le temps du
    défilement (7 s au plus) : c'est aussi le cas d'une bulle de volume dont le nom du
    lecteur est trop long.
- Animation : entrée en 0,2 s (fondu, 4 pt de descente avec un léger rebond ; sous
  Windows, 4 px de **montée** depuis la barre des tâches, à valider), sortie
  en fondu de 0,25 s. L'échelle de 0,96 à 1 de la maquette n'est pas appliquée : la vue
  de verre ignore la transformation de son calque (D4). Avec « réduire les animations » (Windows : « Effets d'animation » désactivés,
  `SPI_GETCLIENTAREAANIMATION`) : fondu de
  0,15 s sans mouvement, et **pas de défilement** : après la pause du début, le texte
  s'efface (0,2 s) et réapparaît calé sur sa fin (0,2 s).
- **Désactivable** dans les Réglages.

Réglages validés par le spike de l'étape 3 (macOS), conservés par la passe design :
- coins arrondis par le `cornerRadius` de `NSGlassEffectView` (le spike arrondissait
  un fond flouté par une image de masque, car arrondir le calque laissait voir le
  rectangle de la fenêtre aux coins ; ce fond est retiré en A2) ;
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

Réglages validés par D4 (macOS 27.2) :
- lignes qui défilent : des `CATextLayer` (AppKit ne dessine un libellé que sur sa
  partie visible : la fin d'un titre long restait vide), déplacés en Core Animation à
  vitesse constante ;
- rendu « vibrant » dans le verre : AppKit dessine ses libellés à travers un filtre de
  composition privé (`vibrantColorMatrixSourceOver`). Ce filtre ne rend comme un vrai
  libellé que sur **un seul calque de texte, sans masque** dans son sous-arbre. Un
  masque (dégradé des fondus, ou même un simple rognage), un texte pré-rendu en image
  ou plusieurs calques sous un même filtre font aplatir le groupe par Core Animation :
  le titre passe en gris uni (mesuré sur fond blanc : 71 contre 58 pour un vrai
  libellé). D'où, pour chaque ligne :
  - un libellé AppKit vide, dont AppKit règle le filtre selon l'apparence ;
  - les fondus faits de **bandes** de 1 pt (12 de chaque côté, plus une bande
    centrale) : chaque bande est une fenêtre (`masksToBounds`) qui porte sa propre copie
    du filtre et un seul `CATextLayer` avec tout le texte. L'opacité de chaque bande
    dessine le fondu ; le défilement déplace tous les calques de texte ensemble ;
  - AppKit ne met le filtre à jour qu'à l'affichage de la fenêtre : la bulle appelle
    `displayIfNeeded` sur sa fenêtre avant de le copier, sinon le premier affichage
    après un passage clair/sombre garde l'ancien filtre ;
  - mesuré : identique au pixel près à un vrai libellé (clair), et avec « Réduire la
    transparence » ;
- les textes sont libérés quand la bulle se cache (28 Mo au lieu de 33) ;
- la mise en page, les hauteurs, la position sous l'encoche et le calcul du défilement
  sont dans `osd/layout.rs`, indépendants de la plateforme. Métriques Windows (C1),
  d'après les maquettes : marges de 14 et 16 px, icône de 18 px puis 12 px, donc 220 px
  de texte à 280 px ; lignes de 18 px (titre 14 px semi-gras) et 16 px (artiste et nom
  du lecteur en 12 px) ; barre de 4 px ; « 100 % » sur 36 px en 13 px. Sous Windows, les
  fondus sont un dégradé d'opacité (pas de bandes : le problème du filtre « vibrant »
  n'existe pas), de mêmes valeurs que les bandes.

### Quand l'OSD est désactivé
L'erreur d'une **action ratée** (raccourci, clic du menu) reste visible ailleurs :
- dans l'icône du tray, un **triangle ⚠ orange remplace la molette** (§6 *Icône*) ;
- la première ligne du menu affiche cette erreur, jusqu'à la prochaine action réussie
  (« Sonos injoignable » part aussi avec la prochaine découverte réussie). Cette ligne
  est là aussi quand l'OSD est activé.

Un **échec en fond** (découverte, rafraîchissement) n'ajoute ni ligne « Erreur : » ni
triangle : quand plus rien n'est pilotable, l'en-tête le dit (« Sonos injoignable »,
« Aucun lecteur trouvé ») et l'icône montre le triangle, OSD activé ou non ; tant
qu'un lecteur est pilotable (l'app Spotify du Mac, par exemple), rien ne signale les
Sonos qui ne répondent pas. Choix de l'utilisateur (07/12/2026) : loin de chez lui, il
aurait sinon eu le triangle toute la journée, et la ligne « Erreur : Sonos
injoignable » alors que Spotify marchait sur le Mac. La ligne de permission Réseau
local (§6) reste comme avant.

Les états « Reconnexion nécessaire » et « Hors ligne » utilisent toujours ce mécanisme,
que l'OSD soit activé ou non.

## 6. Menu du tray

```
⚠ Erreur : Sonos injoignable          (jusqu'au prochain succès, §5)
♪ Titre                               (informatif ; l'artiste dessous)
  Artiste
🔈 Nom du lecteur · 45 %              (informatif : « Spotify », « Arc Ultra + One (Sonos) »…)
   🔈 ━━━━━━━━●────────── 🔊          (curseur de volume, G1)
   Son coupé                          (ligne à coche, G1)
──────────────                        (mode API connecté seulement, E3 :)
 Lire sur                             (titre de section)
 (●) MacBook Air                      (une ligne par appareil, l'actif en couleur d'accent)
 (○) iPhone
──────────────
⏮ Précédent                 ⌃⌥⌘←
⏯ Pause                     ⌃⌥⌘ Espace   (« Lecture » quand la cible est en pause)
⏭ Suivant                   ⌃⌥⌘→
──────────────
✓ Lecture aléatoire                   (lignes à coche, G1)
  Répétition
──────────────
⚙ Réglages…                 ⌘,
⇩ Mises à jour…                       (vérifie tout de suite, G3 ; version dans Réglages)
⏻ Quitter                   ⌘Q
```
- Une icône SF Symbol (image *template*) sur chaque ligne : `music.note`, `hifispeaker`,
  `backward.fill`, `play.fill` / `pause.fill`, `forward.fill`, `gearshape`,
  `arrow.down.circle`, `power`. **macOS 27 masque par défaut les images des lignes de
  menu** (`NSMenuItem.preferredImageVisibility`, absent de macOS 26) : Tinydial suit le
  système (pas d'icônes sur macOS 27, icônes sur macOS 26), sauf l'icône d'alerte
  orange des lignes d'erreur et de permission, toujours visible (choix de
  l'utilisateur, D2). Segoe Fluent Icons sous Windows.
- Précédent, Lecture/Pause et Suivant sont **trois lignes**, avec le raccourci affiché à
  droite par le système (seulement s'il est enregistré). Le spike de D2 a écarté la
  rangée « palette » ⏮ ⏯ ⏭ : macOS n'y affiche pas d'infobulle, donc nulle part où
  montrer les raccourcis (choix de l'utilisateur, D2). Le menu est le même sur macOS 26
  et 27, et sous Windows.
  - ⏯ dit « Pause » pendant la lecture, « Lecture » sinon ;
  - les trois lignes sont grisées sans lecteur, et pour un groupe Sonos sur son entrée
    TV ou ligne ;
  - un clic fait la même chose que le raccourci (bulle comprise).
- **Volume, mute, lecture aléatoire, répétition** (choix de l'utilisateur en G1,
  03/12/2026) :
  - sous la ligne du lecteur, un **curseur de volume** de 0 à 100, comme le réglage Son
    du Centre de contrôle (petit haut-parleur à gauche, grand à droite). Le menu reste
    ouvert pendant qu'on le fait glisser ; chaque position passe par la logique de
    volume du §4 (bulle comprise, anti-rebond, relatif pour les Sonos). Il montre le
    volume de la cible, 0 quand le son est coupé ; grisé sans lecteur ou sans volume
    connu. Un rafraîchissement ne le déplace pas pendant qu'on le tient ;
  - juste dessous, la ligne à coche **« Son coupé »** (le mute va avec le volume, choix
    de l'utilisateur), cochée quand le son est coupé. Son coupé, la ligne du lecteur
    dit « Spotify · son coupé » ;
  - une section **« Lecture aléatoire »** et **« Répétition »**, deux lignes à coche
    sous Suivant ;
  - les trois lignes à coche montrent leur raccourci comme les autres, sont grisées
    sans lecteur, et « Lecture aléatoire » et « Répétition » aussi pour un groupe Sonos
    sur son entrée TV ou ligne. Un clic fait la même chose que le raccourci ;
  - images (macOS 26) : `speaker.slash`, `shuffle`, `repeat`.
  - Windows (C) : le menu natif de la zone de notification ne peut pas porter de
    curseur ; les lignes à coche, oui. Le curseur reste à trouver en C (fenêtre propre
    à Tinydial, ou rien).
  - Réalisation macOS du curseur : une vue propre (haut-parleurs `speaker.fill` et
    `speaker.wave.3.fill` en 12 pt, `NSSlider` continu de 0 à 100) qui prend la largeur
    du menu ; chaque valeur nouvelle part vers le contrôleur (`Msg::SetVolume`), qui la
    passe à la machine de volume comme une cible absolue (`Press::To`). Une lecture
    tardive ne la défait pas.
- **Largeur du menu** (choix de l'utilisateur en G1, en deux temps) : la colonne des
  titres prend la ligne la plus longue, celle des raccourcis le plus large (« ⌃⌥⌘
  Espace »), et le curseur remplit le reste.
  - **Mises à jour** (G3, §8 *Releases*) : la ligne vérifie tout de suite, même si le
    réglage des mises à jour est désactivé. Quand une version est téléchargée et
    vérifiée, elle devient « Installer la version x.y.z et relancer » : un clic
    installe et relance (~1 s). Pendant la vérification et le téléchargement, la ligne le
    dit et est grisée. Une vérification demandée répond par une bulle (à jour, version
    prête, erreur) ; une vérification automatique ne dit rien, sauf la ligne
    « Installer… ». Textes (`messages.rs`, français et anglais) validés par
    l'utilisateur le 12/12/2026.
  - La ligne des mises à jour dit seulement « Mises à jour… » (« Check for
    Updates… ») ; la version est dans Réglages → Général.
  - **Largeur fixe** : titre, artiste et nom du lecteur sont des lignes dessinées par
    Tinydial (vues propres, comme le curseur), qui prennent la largeur du menu et
    coupent leur texte avec « … ». La largeur ne dépend plus du morceau : **243 pt** en
    français, 259 pt en anglais (avant G1 : 373 pt, plus avec un titre long ; 257 et
    273 pt jusqu'à D6, où l'icône des lignes d'alerte cachées gardait une colonne
    d'images). Le conseil sous « Aucun lecteur trouvé » reste entier (261 pt).
  - **Lignes d'alerte** (erreur, autorisations) : dessinées par Tinydial aussi (D6,
    choix de l'utilisateur, 12/12/2026), elles n'élargissent plus le menu. Avant, lignes
    ordinaires, elles l'élargissaient tant qu'elles étaient là (458 pt avec « Autoriser
    Tinydial à utiliser les touches média… », vu par l'utilisateur en C), par leur texte,
    par la colonne d'images de leur icône et par la colonne des raccourcis. Elles :
    - prennent la largeur du menu, sur **3 lignes au plus** (coupées avec « … ») ;
    - montrent l'icône d'alerte orange dans la colonne des coches quand le menu la
      montre, le texte aligné sur les autres titres ; sinon, l'icône à la place du texte
      et le texte 20 pt plus loin ;
    - ont 24 pt de haut sur une ligne et le survol des lignes du menu (couleur d'accent,
      coins arrondis, texte blanc), mesurés pareils au pixel près sur macOS 27 ;
      cliquables (une autorisation) ou grisées (l'erreur) ;
    - textes raccourcis (choix de l'utilisateur) : « Autoriser le pilotage de
      Spotify… », « Autoriser le réseau local… », « Autoriser les touches média… » ;
      « Allow Spotify Control… », « Allow Local Network… », « Allow Media Keys… ».
    Sur macOS 26 (images visibles), l'icône va dans la colonne d'images : **à vérifier**.
  - Ces lignes suivent la colonne des coches, que macOS ne montre que si une ligne est
    cochée (les titres reculent de 13,5 pt sans elle). Mesuré sur macOS 27, images
    masquées ; sur macOS 26, elles dessinent aussi leur image (`music.note`,
    `hifispeaker`), avec des marges **à vérifier** sur cette version.
- **« Lire sur »** (mode API connecté seulement, E3 ; choix de l'utilisateur en G1) : une
  section entre le volume et Précédent, comme « Sortie » dans le menu Son de macOS. Titre
  de section (`NSMenuItem.sectionHeader`), puis une ligne par appareil de
  `GET /me/player/devices` : son nom, une icône ronde selon son `type`
  (`laptopcomputer`, `desktopcomputer`, `iphone`, `hifispeaker`, `tv`…), l'appareil
  actif dans un rond en couleur d'accent. Lignes dessinées par Tinydial (vues propres),
  car macOS 27 masque les images des lignes. Un clic transfère la lecture (§4 *API
  Spotify : changement d'appareil*). Pas de raccourci.
- Titre, artiste et nom du lecteur sont coupés par Tinydial à la largeur du menu
  (*Largeur du menu*), sur deux lignes. Windows : « Titre – Artiste » sur une ligne du
  menu natif, qui l'élargit (à revoir en C).
- Réalisation macOS : un menu AppKit (items, cible et délégué propres à Tinydial) dans le
  `NSMenu` d'un menu muda vide, que `tray-icon` ouvre au clic. Les changements passent
  par la file principale de GCD, qui tourne pendant qu'un menu est ouvert (pas les
  événements de Tauri) : un menu ouvert suit les lectures qui reviennent, et le menu
  qui s'ouvre attend la sienne (*Rafraîchissement*). L'app déclare le français et
  l'anglais (`CFBundleLocalizations`, l'anglais en `CFBundleDevelopmentRegion`) :
  macOS écrit « Espace » ou « Space » dans les raccourcis, selon la langue de Tinydial
  (§1 *Langues*).
- Réalisation Windows (C, écrite après la fusion de D2, non testée) : le menu de Tauri
  (muda) avec les mêmes lignes, que `tray-icon` ouvre au clic gauche ou droit.
  - Les lignes facultatives (erreur, titre) sont insérées et retirées : le menu de
    Tauri ne sait pas les cacher. Titre et artiste sur une ligne, « Titre – Artiste » ;
    pas de sous-titre, donc pas de « Lancez Spotify ou vérifiez le réseau Sonos ». Un
    menu Win32 ne coupe pas le texte : Tinydial le coupe à 60 caractères (« … »), et double
    les `&`.
  - Icônes Segoe Fluent Icons (Segoe MDL2 Assets sous Windows 10) : `MusicNote`,
    `Speakers`, `Previous`, `Play` / `Pause`, `Next`, `Setting`, `Document`, `Download`,
    `PowerButton`, `Warning` en orange. Tinydial les dessine à l'échelle de la barre des
    tâches (16 px à 100 %) et les pose sur le menu lui-même (muda les dessinerait à
    16 px à toute échelle). Gris comme le texte sur une ligne grisée.
  - Le menu suit le mode Windows, comme la barre des tâches d'où il s'ouvre : Tinydial
    force le mode clair ou sombre de ses menus (fonction non documentée de Windows,
    déjà utilisée par tao), et ses icônes suivent.
  - Raccourcis écrits par Tinydial après la commande : « Ctrl+Alt+Maj+→ », « Ctrl+Alt+Maj+
    Espace » (noms de Windows en français, flèches en symboles ; choix de l'utilisateur,
    C, 01/12/2026). La touche s'écrit comme dans les Réglages (§7 *Raccourcis*) : même
    lettre selon la disposition du clavier, mêmes noms de touches (une seule liste,
    choix de l'utilisateur, C, 02/12/2026) ; modificateurs dans l'ordre de Windows
    (« Win+Ctrl+Alt+Maj+A »). En anglais : « Ctrl+Alt+Shift+→ »,
    « Ctrl+Alt+Shift+Space ». Réécrits à chaque ouverture du menu.
  - Pas de ligne de permission : Windows n'en demande pas pour piloter Spotify, et Tinydial
    n'ajoute pas de règle de pare-feu (§4 *Sonos*).
- Anglais (D5) : les commandes en majuscules de titre, comme les menus de macOS
  (« Previous », « Play », « Settings… », « Tinydial x.y.z — Check for
  Updates », « Quit », « Allow Spotify Control… », « Allow Local Network… », « Allow Media
  Keys… ») ; les lignes d'état en minuscules (« Looking for players… », « No player
  found », « Error: … »). Le volume s'écrit « 45 % » en français (espace fine
  insécable, comme la bulle) et « 45% » en anglais.

### Variantes de l'en-tête
- Au démarrage : « Recherche des lecteurs… ».
- Aucun lecteur (Spotify fermé, aucune Sonos, et mode API désactivé ou sans appareil
  actif) : « Aucun lecteur trouvé », avec le sous-titre « Lancez Spotify ou vérifiez le
  réseau Sonos ». Un groupe Sonos connu mais injoignable : « Sonos
  injoignable » (§1, règle 8). Les trois commandes sont grisées, et l'icône montre le
  triangle orange (§6 *Icône*), OSD activé ou non.
- Mode API, reconnexion nécessaire ou à J-7 : voir §3.
- Permission macOS manquante : la ligne nomme la permission, avec une icône d'alerte
  orange, et elle est **cliquable** (ouvre la page concernée des Réglages Système) :
  - Automatisation : « Autoriser le pilotage de Spotify… », après un refus (`-1743`),
    jusqu'à la prochaine lecture réussie de Spotify ;
  - Réseau local : « Autoriser le réseau local… », jusqu'à la prochaine
    découverte réussie. Elle repose sur un indice (échec de la découverte avec
    `EHOSTUNREACH`, §9 B3) : aucune API ne dit si la permission est accordée ;
  - Accessibilité (G2) : « Autoriser les touches média… », quand
    les touches média sont activées (§7) et que la permission manque
    (lue auprès de WindowServer, §2), jusqu'à ce qu'elle soit accordée.
- Erreur d'une action (raccourci, clic du menu) : « Erreur : <message> » au-dessus de
  l'en-tête, avec l'icône d'alerte orange, jusqu'au prochain succès (§5). Pas pour un
  échec en fond (découverte, rafraîchissement) : l'en-tête le dit déjà (choix de
  l'utilisateur, 07/12/2026).

### Icône
- macOS : image *template* de 18 pt (PNG de 18 et 36 px dans la même image, pour les
  écrans non Retina et Retina), la molette pleine (`design/tray/tray-2b.svg`).
- Windows : les images de `design/tray/volume/` en noir, une bande par taille
  (`icons/windows-tray/volume-N.png`, 16, 20, 24, 32, 40 et 48 px, de 100 % à 300 %) ;
  l'app prend la taille de la mise à l'échelle de la barre des tâches, teint le glyphe
  en blanc sur une barre sombre et en noir sur une claire (mode Windows), et change
  d'image en direct quand le mode ou l'échelle change. Testé sur le PC en C (netteté,
  tailles, échelles 100 à 150 %, mode clair et sombre).
- **L'icône montre le volume** (décision de l'utilisateur, 30/11/2026, réalisée en D2) :
  l'aiguille de la molette tourne selon le volume de la cible courante, par crans de
  10 %, et l'arc est un trait plein jusqu'au volume, puis des points pour les crans
  restants (à 50 % : une moitié pleine, une moitié en points). Images dans
  `design/tray/volume/`. Choix de l'utilisateur (D2) :
  - volume arrondi au cran le plus proche, sauf que 0 % et 100 % ne s'affichent que pour
    un volume exactement nul ou maximal (à 3 %, l'icône montre 10 %) ;
  - sans lecteur, ou volume pas encore lu : l'icône fixe (molette pleine, arc plein) ;
  - son coupé : l'image 0 %, pour l'app Spotify (volume 0) comme pour un groupe Sonos
    en sourdine, dont la sourdine est lue avec son état (G1) ;
  - groupe Sonos : le volume du groupe, comme la ligne du menu ;
  - **rien à piloter** (« Sonos injoignable », « Aucun lecteur trouvé »), que la bulle
    soit activée ou non, et **action ratée avec l'OSD désactivé** (§5) : un **triangle
    ⚠ orange remplace la molette**, l'arc continue de montrer le volume (l'arc fixe sans
    cible). Pas de triangle tant qu'un lecteur est pilotable, même si les Sonos ne
    répondent pas (choix de l'utilisateur, 07/12/2026). La règle (`icon_choice`) est
    commune à macOS et Windows ; l'icône de Windows la suit depuis D2 (vérifié sur le
    PC en C, C7). Spotify quitté ou lancé : le triangle (ou la nouvelle cible) arrive
    aussitôt, sans clic (C8, §6 *Rafraîchissement*). Sur macOS, cette image n'est pas *template* : elle est
    dessinée à chaque affichage, l'arc dans la couleur de texte de la barre des menus
    (`labelColor`, même gris que les icônes *template*, mesuré), le triangle en
    `systemOrange`. Elle remplace la pastille monochrome P1 de D1, qui attirait trop peu
    l'œil (décision de l'utilisateur, D2). Sous Windows, l'app efface la molette (même
    cercle que sur macOS) et pose le triangle dans l'orange de la bulle (#FF9F0A sur une
    barre sombre, #FF9500 sur une claire).
- Le volume vient du rafraîchissement de l'état ci-dessous.

### Rafraîchissement de l'état
Le menu montre la cible qu'une action viserait (§1), son état, son titre et son volume.
Une lecture : les lecteurs (comme pour une action), puis l'état de la cible
(~50 ms : état, titre et volume ; pour un groupe Sonos, aussi sa source). Depuis G1,
aussi la sourdine, la lecture aléatoire et la répétition (§4) ; une action qui les
change met le menu à jour d'après sa réponse.
- Au démarrage, et après chaque action (la bulle donne déjà l'état : Lecture/Pause
  change tout de suite, le nouveau titre arrive avec celui de la bulle).
- **Quand l'app Spotify se lance ou se termine** (décision de l'utilisateur, 13/12/2026,
  C8) : menu, icône et cible tout de suite, sans attendre le polling (jusqu'à 60 s en
  pause avant). macOS : notifications `NSWorkspaceDidLaunchApplicationNotification` et
  `…DidTerminateApplicationNotification` de `com.spotify.client` ; Windows :
  événement `SessionsChanged` des contrôles média (SMTC), quand la session de Spotify
  apparaît ou disparaît (la source que Tinydial lit pour Spotify ; aucun sondage).
  Une lecture en cours peut dater d'avant le changement : elle est refaite une fois
  finie. Rien pendant la veille ou le verrouillage (le réveil et le déverrouillage
  relisent tout). Tinydial ne lance jamais Spotify. Au lancement, la lecture attend
  1,5 s : avant, Spotify ne donne pas de volume (Windows : pas encore de session dans
  le mélangeur) ou un faux (macOS : 0 pendant ~0,6 s), et l'icône clignotait.
- **Quand Spotify commence ou arrête de jouer** (décision de l'utilisateur, 13/12/2026,
  C9) : même relecture immédiate, puis une seconde 1 s après. macOS : notification
  distribuée `com.spotify.client.PlaybackStateChanged` (son « Player State »), retenue
  seulement quand l'état change ; Windows : événement `PlaybackInfoChanged` de la
  session média de Spotify, retenu seulement quand « en lecture » change.
- **Une nouvelle cible s'affiche avec son volume** (C9) : quand une relecture change de
  cible, le menu et l'icône gardent l'ancienne jusqu'à ce que le volume de la nouvelle
  soit lu (50 à 150 ms), au lieu de passer par « sans volume ». Une lecture ratée
  montre la cible sans volume.
- **À l'ouverture du menu** (`menuNeedsUpdate:` ; sous Windows, l'appui sur le bouton,
  le menu s'ouvrant au relâchement) : le menu attend la lecture, 200 ms au plus (75 à
  86 ms mesurés avec l'app Spotify sur le Mac), et s'ouvre à jour. Au-delà, il s'ouvre avec le dernier état connu et change quand la
  lecture revient (sans attente, il changeait ligne par ligne sous les yeux : cible,
  volume, titre, ce qui le faisait clignoter, vu par l'utilisateur en D2).
- Polling adaptatif, compté depuis la dernière lecture ou action :
  - **15 s** si la cible joue (y compris un groupe sur l'entrée TV ou ligne : la télé
    éteinte est vue en 15 s au plus, C9) ;
  - **60 s** en pause avec un appareil actif ;
  - **5 min** sans appareil ;
  - **suspendu** pendant la veille et le verrouillage de session (y compris le
    changement d'utilisateur), avec une lecture immédiate au réveil et au
    déverrouillage.
  - Pendant la veille, les changements de réseau et les nouveaux essais de découverte
    attendent aussi le réveil, qui relance l'une et l'autre. En effet, Power Nap
    réveille le Mac par moments sans signaler de réveil : avant, chacun de ces réveils
    partiels relançait la découverte et la lecture des lecteurs (vu le 08/12/2026, choix
    de l'utilisateur : les ignorer).
- À chaque rafraîchissement (ouverture du menu comprise), les trois lignes à coche
  (Son coupé, Lecture aléatoire, Répétition) sont comparées à l'état voulu et remises en
  ordre, avec un avertissement dans le journal. Le 07/12/2026, « Son coupé » s'est
  affichée cochée sous « Sonos injoignable » alors que Tinydial ne l'avait jamais
  cochée (journal : aucune sourdine lue, menu jamais ouvert depuis une capture sans
  coche). La cause n'est pas trouvée et ne se reproduit pas. Comme le menu n'est
  réappliqué que quand son contenu change, la coche restait.
- L'app Spotify locale et les coordinateurs Sonos sont relus en local aux mêmes moments
  (quelques ms par requête). La découverte SSDP n'est relancée que dans les cas prévus
  au §4 *Sonos* : au **réveil**, et après un **changement de réseau** (adresse IPv4
  globale ou d'une interface, `SCDynamicStore`), 2 s après le dernier changement d'une
  rafale. Le journal ne note les lecteurs qu'à leurs changements.
- Sous Windows (C, écrit, non testé) : veille et réveil par `WM_POWERBROADCAST`
  (`PBT_APMSUSPEND`, `PBT_APMRESUMEAUTOMATIC`), verrouillage et changement d'utilisateur
  par `WTSRegisterSessionNotification`, réseau par `NotifyUnicastIpAddressChange`
  (adresses IPv4 qui apparaissent ou disparaissent). Windows répète certains de ces
  messages (deux « reprise » au réveil par l'utilisateur ; verrouillage puis
  déconnexion de la console au changement d'utilisateur) : Tinydial n'en garde qu'un.

## 7. Réglages et configuration

### Fenêtre Réglages
Sur macOS, quatre onglets avec icône dans la barre d'outils ; sous Windows, un volet de
navigation à gauche, comme les Paramètres de Windows 11. Ordre, le même sur les deux
systèmes : **Général, Raccourcis, Lecteurs, Mode API** (choix de l'utilisateur pendant les
essais de C, 12/12/2026, tâche D6 ; jusque-là Lecteurs, Mode API, Raccourcis, Général).
À la première ouverture, les Réglages montrent le premier onglet ; ensuite, le dernier
montré (mémoire seulement). Les sections ci-dessous gardent l'ordre de leur écriture. Contrôles natifs imités, couleur d'accent du système transmise
par Rust (Windows : `UISettings`, la nuance foncée en clair et la claire en sombre,
comme la bulle). Sous Windows, la page et sa barre de titre suivent le mode des
applications, comme les autres fenêtres ; la bulle et le menu suivent le mode Windows.
- **Lecteurs** :
  - état de l'app Spotify locale (lancée ou non, permission Automatisation). Sous
    Windows : lancée si un processus `Spotify.exe` tourne, et pas de ligne
    Automatisation, ni rien à sa place (pas de permission ; décision du chef de projet,
    C, 02/12/2026) ;
  - pilotage des Sonos du réseau local (défaut oui), avec la liste des enceintes
    trouvées. Désactivé, l'app ne lance aucune découverte, et macOS ne demande donc pas
    la permission Réseau local.
- **Mode API Spotify** (avancé, désactivé par défaut). Avant E3, l'onglet est visible
  avec l'interrupteur désactivé, « Disponible dans une prochaine version », et
  l'avertissement du §1 (décision D3, 02/12/2026). Avec E3 :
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
    fonctionne aussi en AZERTY. Windows enregistre une touche virtuelle, que la
    disposition place : Tinydial enregistre celle que donne la touche physique dans la
    disposition courante (AZERTY : la touche de `KeyQ` s'enregistre comme `KeyA`, et le
    raccourci se déclenche bien sur la touche marquée A). Une touche de signe sans
    équivalent connu (« ! » de l'AZERTY) est refusée comme par l'OS (C, 02/12/2026).
  - **Modificateurs** : jusqu'en G2, la combinaison devait contenir **Cmd ou Ctrl** sur
    macOS, **Ctrl, Alt ou Win** sous Windows. **Règle levée** sur les deux (choix de
    l'utilisateur, 05/12/2026 : « c'est au user de faire un bon shortcut », par exemple
    F23 ou F24 seules, réservées à cet usage sur un clavier programmable) :
    - macOS (G2) : toute combinaison, même sans modificateur (F13 seule), sauf ce que
      macOS 15+ refuse lui-même : **Option ou Option + Maj comme seuls modificateurs**,
      et l'interface le dit clairement. macOS ne connaît pas F21 à F24 (codes de touche
      jusqu'à F20). Touche sans modificateur acceptée par `RegisterEventHotKey` :
      **vérifié** (05/12/2026, F6 seule enregistrée et déclenchée, 50 à 70 ms) ;
    - Windows (C10, 18/12/2026) : toute touche, même seule (F24, une flèche, une
      lettre), sauf ce que `RegisterHotKey` refuse lui-même : le message « raccourci
      déjà pris » existant. F13 à F24 sont saisies par leur code (`F24`) et
      enregistrées comme `VK_F24`. Une lettre seule bloquerait la frappe partout :
      aucune règle ajoutée, c'est au user de choisir.
  - **Touches média** : elles ne passent pas par ces champs, elles ont leur interrupteur
    (ci-dessous). Un champ les refuse, avec un message qui renvoie à l'interrupteur
    (choix de l'utilisateur, 05/12/2026).
  - Détection des conflits entre actions ; erreur affichée si l'OS refuse
    l'enregistrement (raccourci déjà pris), et l'ancien raccourci revient.
  - Les noms des touches suivent la disposition du clavier (AZERTY : la touche
    physique `KeyQ` s'écrit « A »), dans les Réglages comme dans le menu (macOS :
    `UCKeyTranslate` ; Windows : `ToUnicodeEx` sur la disposition de la fenêtre au
    premier plan).
  - Windows : une seule liste de noms pour les Réglages et le menu (choix de
    l'utilisateur, C, 02/12/2026) : Maj, Espace, Entrée, Tab, Échap, Retour arrière,
    Suppr, Inser, Origine, Fin, Pg préc, Pg suiv ; en anglais Shift, Space, Enter,
    Esc, Backspace, Delete, Insert, Home, End, Page Up, Page Down. Modificateurs dans
    l'ordre de Windows : « Win + Ctrl + Alt + Maj + A » dans les Réglages,
    « Win+Ctrl+Alt+Maj+A » dans le menu (choix de l'utilisateur, C, 02/12/2026).
  - Un raccourci gardé par une autre app (⌘Espace de Raycast ou de Spotlight)
    n'arrive jamais au champ : l'autre app s'ouvre, Tinydial perd le focus et la saisie
    s'annule.
  - Bouton ✕ pour effacer, et bouton « Valeurs par défaut ».
  - Lignes, dans l'ordre (G1) : Volume +, Volume −, Couper le son, Lecture / Pause,
    Suivant, Précédent, Lecture aléatoire, Répétition. **Couper le son, Lecture
    aléatoire et Répétition n'ont pas de raccourci par défaut** (choix de l'utilisateur,
    03/12/2026 : pas de conflit avec d'autres apps ; une lettre suivrait la touche
    physique, ⌃⌥⌘M s'afficherait « ⌃⌥⌘, » en AZERTY ; G2 traitera peut-être la touche
    mute du clavier). Le changement d'appareil n'a pas de raccourci.
  - **Touches média du clavier** (G2, choix de l'utilisateur, 05/12/2026), sous la
    liste : un interrupteur, **désactivé par défaut**, une phrase qui explique ce
    qu'il fait (§4 *Touches média du clavier*) et pourquoi macOS demande la permission
    Accessibilité (Tinydial ne lit que ces six touches), et l'état de la permission
    (« Accordée » ou « Manquante », avec un bouton « Autoriser… »), comme
    l'Automatisation de l'onglet Lecteurs.
    - À l'activation : Tinydial demande la permission à macOS
      (`AXIsProcessTrustedWithOptions`) et ouvre la page Accessibilité des Réglages
      Système. Si macOS n'y ajoute pas Tinydial (vu avec l'app d'essai, §9 G2),
      l'explication dit de l'ajouter avec **+**.
    - Permission refusée ou retirée : l'interrupteur reste activé, les touches vont au
      système, et le menu affiche la ligne de permission (§6). Retirée pendant
      l'interception : Tinydial l'arrête aussitôt (bug de macOS, §9 G2 ; en 0,5 s, vérifié
      le 12/12/2026).
    - Permission accordée plus tard : Tinydial le voit seul, sans redémarrage.
    - Nom de la liste (choix de l'utilisateur, 07/12/2026) : macOS 27 a renommé
      « Accessibilité » en « Contrôle de l'appareil et accès aux données » (*Device
      Control and Data Access* ; même clé `ACCESSIBILITY` dans les textes des Réglages
      Système, constaté en 27.2). Les Réglages de Tinydial donnent **le chemin du macOS
      en cours** (27 et suivants : le nouveau nom ; 26 : « Accessibilité »). Le libellé
      de la ligne et le pied du groupe ne nomment plus la liste : « Autorisation de
      lire les touches média », « macOS demande pour cela une autorisation… ».
    - Windows (C) : même interrupteur, **désactivé par défaut aussi** (choix de
      l'utilisateur, 05/12/2026 : même produit sur les deux systèmes ; le hook voit
      passer toutes les touches, ce qui doit rester un choix ; certains antivirus se
      méfient d'une app non signée qui le fait). Pas de permission, donc pas d'état de
      permission.
- **Général** :
  - incrément de volume (2–50, défaut 5) ;
  - groupe **Bulle** :
    - OSD activé (défaut oui). Les réglages suivants sont grisés s'il est désactivé ;
    - « Afficher le nom du lecteur » (défaut non) : le nom du lecteur dans la bulle de
      volume (§5) ;
    - « Largeur de la bulle » : curseur à crans de 260 à 400 pt par pas de 20 (défaut
      280), « Étroite » et « Large » aux extrémités, valeur affichée à droite ;
    - « Vitesse de défilement » : curseur à crans de 20 à 60 pt/s par pas de 5 (défaut
      35), « Lente » et « Rapide » aux extrémités ;
    - **aperçu** : bouger un curseur affiche la vraie bulle à sa place (sous l'encoche,
      ou en bas sous Windows), avec un titre long qui défile à la vitesse choisie,
      rejouée à chaque cran. Pas d'aperçu dessiné dans la fenêtre ;
    - un lien « Valeurs par défaut » apparaît sous le groupe quand une valeur change ;
    - **pas de réglage de transparence** : la bulle suit le réglage « Liquid Glass » et
      « Réduire la transparence » du système (§5).
  - lancement au démarrage ;
  - « Rechercher les mises à jour automatiquement » (G3, **défaut oui**, choix de
    l'utilisateur, 12/12/2026) : une fois par jour, sur GitHub. Désactivé, seule la
    ligne du menu vérifie, à la demande. Sur macOS et Windows (C6) ;
  - « Réinitialiser et quitter » (§8), avec une confirmation dans la ligne même ;
  - en bas : version et lien « Ouvrir le journal ».

Chaque modification est appliquée et sauvegardée immédiatement.

Langue (D5, §1 *Langues*) : la fenêtre est dans la langue de Tinydial. Ses textes sont dans
la table de `messages.rs`, comme les autres ; la webview les reçoit au chargement par la
commande Tauri `texts` : `{ lang: "fr", texts: { NoPlayer: "Aucun lecteur trouvé", … } }`
(`{variables}` non remplies), et pose `lang` sur `<html>`.

### Lancement au démarrage
- Il est **activé automatiquement après la première action réussie** (quel que soit le
  lecteur), et pas au tout premier lancement.
- macOS : seulement si l'app est dans `/Applications` ou `~/Applications`. Sinon, les
  Réglages affichent « Déplacez Tinydial dans Applications pour activer le lancement au
  démarrage » (problème de translocation).
- **L'état de l'OS fait foi** (élément d'ouverture `SMAppService` sur macOS, visible
  dans Réglages Système → Général → Ouverture ; clé `HKCU\…\Run` sur Windows, chemin
  entre guillemets, et éteint si l'utilisateur l'a désactivé dans le Gestionnaire des
  tâches, onglet « Applications de démarrage »). Au
  démarrage, le TOML est réconcilié avec cet état : `launch_at_login` prend la valeur
  de l'OS, sauf s'il est absent et que l'OS dit non (pas encore décidé). Une version
  hors d'Applications (build de dev, app translocée) ne touche pas à la clé.
- Après la reprise des données de SCVC (F0, ci-dessous) : **on repart de zéro**
  (choix de l'utilisateur, 03/12/2026). `launch_at_login` est effacé, quelle que soit
  sa valeur, et se décide de nouveau comme à une première installation. L'élément
  d'ouverture de SCVC appartient à l'ancienne app : macOS ne laisse pas Tinydial le
  retirer ; il ne lance plus rien une fois `SCVC.app` supprimé. Rien pour la clé `Run`
  nommée SCVC sous Windows : SCVC n'y a jamais été publié.

### Dossier de données
- macOS : `~/Library/Application Support/Tinydial/`
- Windows : `%APPDATA%\Tinydial\`

Reprise de SCVC (F0) : au lancement, si le dossier `SCVC` existe à côté et que celui de
Tinydial n'existe pas, il est renommé (avec tout son contenu), et ses journaux
`scvc.log*` deviennent `tinydial.log*`. Un dossier Tinydial existant n'est jamais
touché. Si le renommage échoue (dossier SCVC ouvert par l'ancienne app sous Windows),
Tinydial part d'un dossier neuf et le note dans le journal.

Il contient :
- `config.toml` ;
- `token.json` (§3, mode API uniquement) ;
- `logs/` (§8).

### `config.toml`
```toml
version = 1
volume_step = 5
osd_enabled = true
osd_show_player = false # nom du lecteur dans la bulle de volume
osd_width = 280       # largeur de la bulle : pt sur Mac, px à 100 % sous Windows (260–400)
osd_scroll_speed = 35 # vitesse de défilement, pt/s (20–60)
launch_at_login = true # absent tant qu'il n'est pas décidé (première action réussie)
sonos_enabled = true
sonos_hosts = []      # IP des Sonos, à saisir à la main si la découverte échoue
media_keys = false    # touches média du clavier (G2, §7), désactivées par défaut
update_check = true   # vérification automatique des mises à jour (G3, §8)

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
mute          = ""    # G1 : sans raccourci par défaut
shuffle       = ""
repeat        = ""
# Windows : "Ctrl+Alt+Shift+Up" etc.
```
- Écriture **atomique** (fichier temporaire, puis rename).
- Les clés inconnues sont ignorées ; les clés manquantes prennent la valeur par défaut.
  Une valeur hors bornes de `osd_width` ou `osd_scroll_speed` est ramenée à la borne la
  plus proche (avertissement dans le log) ; une valeur dans les bornes mais hors cran
  (par exemple 290) est gardée telle quelle.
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
- Emplacement : `logs/tinydial.log`.
- Rotation : 512 Ko × 3 fichiers.
- Niveau `info` par défaut.
- Il contient les requêtes Spotify (méthode, endpoint, code, durée), les actions Sonos
  (enceinte, action SOAP, code, durée) et les erreurs.
- **Jamais de token** dans le log.
- Accessible par le lien « Ouvrir le journal » en bas de Réglages → Général. La ligne
  « Ouvrir le journal » du menu est retirée (Mac et Windows, demande de l'utilisateur,
  12/12/2026, D6).

### macOS
- `.dmg` pour puce Apple seulement (`Tinydial_<version>_aarch64.dmg`, cible
  `aarch64-apple-darwin`, A2), non notarisé. `LSUIElement` (pas d'icône dans le Dock).
- Signature : **ad hoc** jusqu'à G3 (`signingIdentity = "-"`). Depuis G3, les releases
  sont signées avec un **certificat auto-signé stable** (choix de l'utilisateur,
  12/12/2026), pour que macOS garde les permissions d'une version à l'autre :
  l'exigence de la signature devient « identifiant + certificat » au lieu de
  l'empreinte du binaire (vérifié en G2, essai 4, pour les touches média ; en G3 pour
  Réseau local, gardé d'ad hoc au certificat et d'une version à l'autre ; Automatisation
  non vérifiée, Spotify étant fermé pendant les essais). Le certificat est créé une fois par l'utilisateur,
  avec une **validité longue** (le changer fait perdre les permissions), et sa clé
  privée ne va que dans son trousseau et les secrets GitHub. Gatekeeper ne l'approuve
  pas : le premier lancement ne change pas (« Ouvrir quand même »). Le passage d'ad hoc
  au certificat fait perdre les permissions **une dernière fois**. Le Developer ID
  d'Apple (99 $ par an, notarisation) réglerait aussi Gatekeeper : écarté pour l'instant.
- Icône de l'app : la molette (Logo-2), en squircle, variantes claire et sombre
  (`design/logo/logo-2-molette-macos-light.svg`, `-macos-dark.svg`), générée par
  `tauri icon`. Sans couleur propre : macOS 26 la teinte lui-même avec l'accent.
- Premier lancement, à documenter dans le README :
  - lancer l'app, refuser l'avertissement, puis Réglages Système →
    Confidentialité et sécurité → **« Ouvrir quand même »** ;
  - alternative : `xattr -dr com.apple.quarantine /Applications/Tinydial.app`.
  - À valider sur la version actuelle de macOS. Écrit dans le README en F1, d'après
    cette spec ; à vérifier sur un Mac non géré, avec le dmg de la release
    (pas fait en F2 : aucun Mac non géré disponible).
- **Mac géré par MDM** (constaté le 28/11/2026 sur macOS 27.2.1, Workspace ONE) : si le
  profil impose `DisableOverride = 1` (`defaults read "/Library/Managed
  Preferences/com.apple.systempolicy.managed" DisableOverride`), « Ouvrir quand même »
  ne fonctionne pas : il réaffiche « Élément « SCVC.app » non ouvert » (vu sous l'ancien nom) (boutons
  « Placer dans la corbeille » et « Terminé », sans « Ouvrir » ni mot de passe), et
  Gatekeeper tue l'app à chaque lancement (« Terminating process due to Gatekeeper
  rejection » dans le journal système). Seule une app signée Developer ID
  et notarisée passerait. Sur un tel Mac, compiler l'app localement (`npx tauri build`),
  car une app compilée sur place n'est pas mise en quarantaine. Retirer la quarantaine
  contournerait la politique de l'employeur : à voir avec son service informatique.
  - Mises à jour (G3) : la version téléchargée par Tinydial n'est pas mise en
    quarantaine, donc Gatekeeper ne la contrôle pas, Mac géré compris : une app
    construite par la CI s'y installe. Sur le Mac géré de l'utilisateur, **mises à jour
    actives** (choix de l'utilisateur, 12/12/2026, informé de ce point ; je
    recommandais de les désactiver jusqu'à l'avis du service informatique).

### Windows
- Installeur **NSIS**, **par utilisateur** (sans droits admin), non signé. Un
  avertissement SmartScreen apparaît, documenté dans le README.
- Icône de l'app : la molette sans plaque (`design/logo/logo-2-molette-windows.svg`), en
  `.ico`.
- WebView2 : bootstrapper téléchargé par l'installeur s'il manque, en silence
  (`webviewInstallMode`). Installeur en français sur un Windows en français, en anglais
  sinon.
- Désinstallation : le modèle NSIS de Tauri retire l'entrée `HKCU\…\Run\Tinydial` ; un
  crochet (`src-tauri/windows/hooks.nsh`) supprime **toujours** `%APPDATA%\Tinydial\`
  (config, `token.json`, journaux), sauf lors d'une mise à jour par-dessus (décision de
  l'utilisateur, 30/11/2026). La case « Supprimer les données de l'application » de
  Tauri ne vise que les dossiers de WebView2.

### Releases
- GitHub Actions sur un tag `v*`, avec les artefacts attachés à la Release GitHub.
- Mises à jour automatiques : **ajoutées avant la v1** (décision de l'utilisateur,
  03/12/2026, G3). Choix de l'utilisateur (12/12/2026) :
  - **vérification** 1 min après le lancement, puis toutes les 24 h tant que Tinydial
    tourne, si le réglage est activé (§7, défaut oui) ; et à la demande par la ligne
    « Mises à jour… » du menu (§6) ;
  - **télécharger, vérifier, puis proposer** : l'archive est téléchargée et sa
    signature vérifiée en arrière-plan ; la ligne du menu propose alors d'installer et
    de relancer. Rien ne s'installe sans ce clic, ni à la fermeture ;
  - mécanisme : `tauri-plugin-updater` (§2). Tinydial lit
    `https://github.com/pesauvage/tinydial/releases/latest/download/latest.json`
    (version, notes, URL et signature par plateforme). Cette adresse ne voit que les
    releases **publiées** : la CI crée des brouillons, rien n'arrive aux utilisateurs
    avant « Publish » ;
  - **signature des mises à jour** : paire de clés Tauri (minisign), générée par
    l'utilisateur ; clé publique dans `tauri.conf.json`, clé privée chez lui et dans
    les secrets GitHub (`TAURI_SIGNING_PRIVATE_KEY`, `…_PASSWORD`). Une archive mal
    signée est refusée, comme une archive signée pour une autre version que celle
    annoncée (`requireSignedVersion`). CI : `createUpdaterArtifacts` (dans
    `tauri.release.conf.json`, pour que les builds locaux n'exigent pas la clé), puis
    un job qui écrit `latest.json` et s'arrête si le tag ne correspond pas à la version
    signée. La version est à monter dans `Cargo.toml`, `tauri.conf.json` et
    `package.json` avant le tag ;
  - macOS : archive `Tinydial.app.tar.gz`, échange atomique des deux bundles
    (`renamex_np`), relance ; mot de passe administrateur seulement si Tinydial ne peut
    pas écrire dans le dossier de l'app. L'archive téléchargée par Tinydial n'est **pas
    mise en quarantaine** : Gatekeeper ne contrôle pas la nouvelle version ;
  - Windows (C6) : l'installeur NSIS lui-même, signé de la même clé
    (`Tinydial_x.y.z_x64-setup.exe.sig`, entrée `windows-x86_64` de `latest.json`).
    Au clic, le plugin le lance en mode *passive* (une fenêtre de progression, aucune
    question), par utilisateur (sans UAC), avec `/UPDATE` (réglages gardés,
    `hooks.nsh`) et `/R` (relance), puis termine Tinydial aussitôt
    (`std::process::exit`) : l'icône du tray est retirée juste avant, sinon un fantôme
    resterait jusqu'au survol. L'installeur relance Tinydial une fois l'ancien
    processus fini : une seule instance. Pas de Mark-of-the-Web, donc pas de
    SmartScreen. Le dossier temporaire de l'installeur (`%TEMP%\Tinydial-x.y.z-updater-…`,
    2,3 Mo) reste ; Tinydial l'efface au lancement suivant ;
  - ce que GitHub voit : l'adresse IP et la version de Tinydial (*User-Agent*), rien
    d'autre (README, *Free and private*).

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
   tag `v*`) : dmg universel (puce Apple seule depuis A2) et installeur NSIS, OK le
   24/11/2026. La validation des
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
- ✅ **A2. Mac minimum : puce Apple et macOS 26** (décision de l'utilisateur, 03/12/2026,
  §1), après G1, sur la branche du jalon G : `minimumSystemVersion` 26.0, build
  `aarch64-apple-darwin` seul (CI et dmg), suppression des replis pour macOS 13 à 25
  (fond de la bulle sans Liquid Glass et `TINYDIAL_OSD_NO_GLASS`, variantes du menu
  sans sous-titre ni images), spec (§1, §2, §5, §6, §8, mentions « non testé macOS 13
  à 26 ») et README (*Requirements*). *Terminé quand* build, tests et CI passent et que
  le code ne garde aucun chemin pour une version antérieure à macOS 26.
  - Fait le 04/12/2026 (branche `milestone-g-extras`, rapport `A2-REPORT.md`),
    macOS 27.2 :
    - retiré : le fond flouté de la bulle (`NSVisualEffectView`, image de masque, filet,
      couleurs sans filtre), `TINYDIAL_OSD_NO_GLASS` et le test `glass_available` ; la
      bulle est toujours un `NSGlassEffectView`. La variante du menu sans sous-titre
      (`setSubtitle:`, macOS 13) était déjà partie avec G1 (lignes dessinées par
      Tinydial) : restaient des commentaires, corrigés ;
    - gardé : les deux tests `respondsToSelector:` de `preferredImageVisibility`, qui
      séparent macOS 26 (images des lignes affichées, propriété absente) de macOS 27
      (images masquées), réunis dans une fonction ; les marges des lignes dessinées avec
      image restent **à vérifier sur macOS 26** (§6) ;
    - `minimumSystemVersion` 26.0 : Tauri l'écrit en `LSMinimumSystemVersion` et en
      fait le `MACOSX_DEPLOYMENT_TARGET` (§2). CI : cible `aarch64-apple-darwin`, dmg
      `Tinydial_<version>_aarch64.dmg` dans
      `src-tauri/target/aarch64-apple-darwin/release/bundle/dmg/` ; runner
      `macos-latest`, qui est l'image macOS 26 arm64 de GitHub depuis l'été 2026 ;
    - vérifié : `cargo build` sans avertissement, `cargo test` (340 tests), `cargo
      check` Windows ; `npx tauri build --bundles app` : `lipo -info` → arm64 seul,
      `LSMinimumSystemVersion` 26.0, `minos 26.0` (`vtool`), signature ad hoc et
      *hardened runtime* ; la commande de la CI rejouée en local (`CI=true`, `--target
      aarch64-apple-darwin`, dmg) donne le même résultat dans le dmg ;
    - captures avant/après (`--osd-remote` et `--tray-remote`, lancés à la suite sur
      le même écran) : 14 bulles (7 en clair sur blanc, 7 en sombre sur noir)
      identiques au pixel près, à un écart infime près sur une (barre de volume) ;
      5 variantes du menu sans aucun pixel écarté de plus de 5 % (le menu s'est
      ouvert 1 pt plus à gauche). Images dans `design/review/out/a2/` ;
    - README (*Requirements*, *Build from source*) validé par l'utilisateur le
      04/12/2026 ;
    - CI sur GitHub (run 47372955536, `dev` à `0006581`, après la fusion de G1 et A2,
      poussé avec l'accord de l'utilisateur) : les deux jobs verts ; artefact
      `tinydial-macOS` = `Tinydial_0.1.0_aarch64.dmg` (2,6 Mo), app arm64 seule
      (`lipo -info`) et `LSMinimumSystemVersion` 26.0 ; installeur Windows produit.
      Reste : les marges des lignes avec image sur macOS 26 (§6).
- 🔄 **A1. Packaging macOS** : installer le dmg produit par la CI (« Run workflow »),
  passer Gatekeeper, vérifier la translocation et l'absence d'icône dans le Dock.
  *Terminé quand* la procédure exacte de premier lancement est notée au §8 et
  fonctionne sur le macOS actuel.
  - 28/11/2026 : dmg de la CI (run 46138055182) universel, signé ad-hoc, *hardened
    runtime* actif, `LSUIElement`. Installé dans `/Applications`, sans translocation.
    Lancé sans quarantaine, l'app tourne normalement.
  - Bloqué sur le Mac de l'utilisateur, géré par MDM (§8 *Mac géré par MDM*) :
    « Ouvrir quand même » ne peut pas réussir. Décision de l'utilisateur : sur ce Mac,
    app compilée localement. La procédure pour un dmg téléchargé reste à valider sur un
    Mac non géré, reportée à F1, puis à F2 (pas de Mac non géré disponible en F1 ; la
    procédure est écrite dans le README d'après le §8).
  - *Hardened runtime* : envoyer des Apple Events à Spotify exige l'entitlement
    `com.apple.security.automation.apple-events` (traité en B2).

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
- ✅ **B2. App Spotify locale, macOS** (§4 *App Spotify locale*) : `NSAppleScript` dans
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
  - Vérifié par l'utilisateur en B4 : lecture locale sur le Mac, Spotify fermé (jamais
    relancé). L'invite Automatisation de l'app compilée et le refus (`-1743`) passent
    en B5.
- ✅ **B3. Backend Sonos** (§4 *Sonos*) : découverte SSDP, topologie des groupes, repli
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
  - Vérifié par l'utilisateur en B4 : lecture lancée depuis l'app Sonos. L'invite
    Réseau local de l'app compilée passe en B5.
- ✅ **B4. Raccourcis + volume + cible + OSD branché** (§1 *Cible des commandes*, §4) :
  remplace `osd_spike.rs` ; raccourcis lus dans la config ; file de commandes ;
  logique de volume (debounce, plafond, fenêtre de 3 s) ; répétition logicielle ; choix
  de la cible ; OSD réel (fondu, « réduire les animations », erreurs).
  *Terminé quand* tous les raccourcis pilotent la bonne cible dans les scénarios du §1,
  et que les tests de la logique de volume et du choix de la cible passent.
  - B4a, logique pure, fait le 28/11/2026 (`src-tauri/src/control/`) : machine à états
    du volume (sans I/O, horloge injectée), choix de la cible (règles 1 à 8), file de
    commandes sérialisée. 50 tests. Choix :
    - chaque appui est borné à 0–100 un par un : à 98, `+5 +5 −5` donne 95 ;
    - rien n'est envoyé pendant une lecture ou une écriture en cours, ni avant le
      premier volume connu. L'envoi dû part au retour de l'appel ;
    - une rafale Sonos se termine après 2 s sans appui : un seul snapshot pour une
      touche maintenue ;
    - un échec abandonne les appuis non envoyés ;
    - les polls sont ignorés pendant une rafale ;
    - la dernière cible est mise à jour à chaque action envoyée, pas au succès ;
    - règle 4 : une Sonos « existe encore » tant que son coordinateur est présent ;
      un appareil API, tant qu'il est l'appareil actif.
  - B4b, raccourcis et OSD, fait le 28/11/2026 (`shortcuts/`, `osd/`, `dev.rs`) :
    raccourcis lus dans la config et enregistrés au lancement, répétition logicielle,
    OSD réel. `osd_spike.rs` est supprimé, mais `--osd-demo` et `--osd-ramp` restent.
    Vérifié à l'écran (captures et films) : toutes les bulles, fondus, mode sombre,
    rampe à 2–3 px par image. Choix :
    - raccourci en double : la première action dans l'ordre de la config le garde,
      les autres sont en conflit et ne sont pas enregistrées ;
    - un autre raccourci pressé pendant une répétition l'arrête ;
    - touches média refusées (il faudrait un event tap, donc la permission
      Accessibilité) ;
    - fondu de 0,12 s à l'apparition et de 0,25 s à la disparition, après 1,2 s
      d'affichage ;
    - bulle de texte de largeur variable (260–480 pt), sinon 40 caractères ne tenaient
      pas ; bulle d'erreur sur 3 lignes au plus (120 caractères), car les messages du
      §4 font jusqu'à ~100 caractères.
  - Constats techniques : le `NSPanel` doit avoir `animationBehavior = None`, sinon
    l'animation système retarde l'affichage suivant et mange son fondu. Couleurs de la
    barre à résoudre sous l'apparence du panneau, sinon le remplissage est noir en mode
    sombre. Le plugin enregistre les raccourcis Windows avec `MOD_NOREPEAT` : la
    répétition logicielle servira aussi sous Windows (C1).
  - B4c, assemblage, fait le 28/11/2026 (`src-tauri/src/player/`, outil `cargo run --
    --dev-actions "vol+ vol- playpause next prev"`) : raccourcis → contrôleur →
    choix de la cible → file → backends → OSD, et en-tête du menu « Cible · N % ».
    193 tests au total. Vérifié sur les vrais appareils avec `--dev-actions` :
    Spotify local (règles 2 et 5), Sonos en Spotify Connect (règle 1 l'emporte, règle 4
    relance la Sonos qu'on vient de mettre en pause), volumes rétablis.
    - Latences mesurées : choix de la cible 12–16 ms si une Sonos joue, 22–67 ms
      sinon ; bulle de volume 22–27 ms après la touche (0 ms pendant une rafale) ;
      Play/Pause 62–88 ms ; « Suivant » ~90 ms, nouveau titre ~420 ms après.
    - Choix : pendant une rafale de volume (2 s sans appui), la cible reste la même,
      sans relire les lecteurs. Le titre est relu à 400 ms, 1 s et 2 s après
      Suivant/Précédent, et une nouvelle action annule l'attente. Pour l'app Spotify
      locale, « Début du morceau » est prédit d'après la position (> 3 s). Erreur dans
      le menu : ligne « Erreur : <message> » au-dessus de l'en-tête, jusqu'au prochain
      succès. Topologie Sonos relue au plus toutes les 30 s, après l'action.
      Permission Réseau local refusée : nouvel essai à l'action suivante et après 5,
      15 et 60 s.
    - Limites connues : une découverte vide au lancement n'est pas relancée avant un
      déclencheur du §4 (réveil, réseau : D2). Après un regroupement dans l'app Sonos,
      une action peut échouer une fois.
  - B4d, fait le 28/11/2026 : exception « même appareil » des règles 4 et 5, règle 7
    sans entrée TV ni entrée ligne. Vérifié sur les enceintes : app Spotify en pause et
    réglée sur la Sonos, la cible est la Sonos (règle 5), volume en UPnP avec snapshot.
    Les morceaux ne sont lus que si l'exception peut jouer (snapshot ~48 ms). 204 tests.
  - Tests de l'utilisateur (28/11/2026) : scénarios Sonos en Connect, Spotify sur le
    Mac, lecture depuis l'app Sonos, Spotify fermé, menu et journal : OK. Wi-Fi coupé :
    « Aucun lecteur trouvé » puis Sonos perdues jusqu'au redémarrage → corrigé en B4e.
  - B4e, fait le 28/11/2026 : une découverte ratée ne vide plus les groupes connus.
    La découverte interroge d'abord les enceintes connues (timeout 500 ms, ~12 ms au
    lieu de ~600 ms avec SSDP), puis SSDP, puis `sonos_hosts`.
    - Échec immédiat (réseau coupé) : groupes en état « inconnu », seulement gardés
      comme dernière cible (règle 4), et découverte relancée avant chaque action
      (quelques ms) ; échec lent (réseau sans Sonos) : groupes « ne répond pas »,
      ignorés par toutes les règles, recherchés en arrière-plan seulement.
    - Nouveaux essais après 5 s, 15 s, 60 s puis toutes les 60 s ; rien ne tourne quand
      tout va bien.
    - Règle 8 : si un groupe connu est injoignable, l'OSD et l'en-tête disent « Sonos
      injoignable » au lieu de « Aucun lecteur trouvé ». 218 tests.
  - Retest Wi-Fi coupé puis rallumé par l'utilisateur : OK (28/11/2026).
- ✅ **B5. Validation du livrable** : dmg de la CI installé ; permissions Automatisation
  et Réseau local demandées une seule fois, y compris après installation d'une nouvelle
  version signée ad-hoc ; une journée d'usage réel.
  - Sur le Mac de l'utilisateur (géré par MDM, §8) : app compilée localement
    (`npx tauri build`) et copiée dans `/Applications`, à la place du dmg de la CI.
  - Test de l'utilisateur du 29/11/2026, macOS 27.2, build 0.1.0 ad-hoc avec *hardened
    runtime* :
    - premier lancement : aucun message Gatekeeper, pas d'icône dans le Dock, icône
      dans la barre des menus. Deux invites, Réseau local et Automatisation, toutes
      deux autorisées ;
    - **troisième invite, imprévue** : celle du coupe-feu de macOS (activé sur ce Mac),
      « Voulez-vous que l'application “SCVC” accepte les connexions réseau
      entrantes ? ». Les réponses SSDP des Sonos arrivent de leur propre adresse, et le
      coupe-feu les prend pour des connexions entrantes, ce qu'il n'accepte pas d'une
      app signée ad-hoc sans accord. Tant que l'invite est ouverte, la découverte ne
      trouve aucune enceinte. Elle ne réapparaît ni au lancement suivant ni avec la
      version 0.1.1. À documenter dans le README (§8) ;
    - **limite constatée** : la découverte vide du premier lancement n'a pas été
      relancée (voir la limite connue de B4c). Il a fallu relancer l'app pour voir les
      Sonos. Décision : relancer une découverte vide après 5, 15 et 60 s (§4), fait
      le 29/11/2026 (`player/controller.rs`, 5 tests, 223 tests verts). Au-delà de ces
      3 essais, le réveil et le changement de réseau (D2) prennent le relais ;
    - menu « Spotify · 55 % », puis tour de raccourcis complet sur l'app Spotify et sur
      le groupe Sonos (« Arc Ultra + One », trouvé en 465 ms) : tout marche, sans
      nouvelle invite ;
    - relance de la même version : aucune invite ;
    - Réglages Système : SCVC une seule fois dans Réseau local, activé ; Automatisation
      `granted` ; coupe-feu « Allow incoming connections » ;
    - **nouvelle version ad-hoc 0.1.1** (CDHash et UUID différents), installée par-dessus
      : **aucune invite** ne revient. Sonos trouvées en 594 ms, Spotify lu, raccourcis
      OK. Contrairement à ce que laissait prévoir TN3179, macOS a gardé les trois
      autorisations ;
    - test facultatif du refus (Spotify décoché dans Automatisation) : la musique
      jouait sur le groupe Sonos en Spotify Connect, donc SCVC a piloté le groupe en
      UPnP (règles 1 et 4), sans avoir besoin de l'app Spotify : tout a continué de
      marcher. Le journal montre bien le refus (`-1743`, « Automation permission
      denied ») à chaque lecture de l'app. La bulle d'erreur n'apparaît que si la cible
      est l'app Spotify : non observée à l'écran, couverte par les tests unitaires (B2).
  - Clos le 29/11/2026 avec ces tests (décision de l'utilisateur). La journée d'usage
    réel est reportée à la fin du jalon C (C5) : l'utilisateur se servira surtout de
    SCVC sur son PC Windows.

### Jalon C — Windows à parité
*Livrable* : le jalon B sur le PC Windows de l'utilisateur.
- Organisation (décision de l'utilisateur, 30/11/2026) : l'utilisateur n'a pas son PC
  sous la main, et Rex n'existe pas sous Windows. Le code Windows est donc écrit sur le
  Mac (compilation contrôlée pour Windows, puis par la CI sur une machine Windows), puis
  testé et corrigé sur le PC par une session Claude Code que l'utilisateur lance avec un
  brief rangé dans le dépôt. D2 avance en parallèle sur le Mac.
- Écriture sur le Mac le 30/11/2026 (branche `milestone-c-windows`, rapport
  `C-REPORT.md`) : **écrit, compilé, non testé** sur un PC. Contrôles : `cargo check
  --target x86_64-pc-windows-msvc` (ressources par `llvm-rc` de Homebrew), tests et app
  liés par `cargo xwin` (SDK de Microsoft, licence acceptée par l'utilisateur), tests
  exécutés par la CI sur `windows-latest` (nouvelle étape `cargo test`) : 249 tests
  verts et installeur NSIS construit (run 46454741150). Brief de la
  session de test du PC : `.claude/windows-test-brief.md` ; résultats attendus dans
  `.claude/windows-test-results.md`.
- Langues (02/12/2026, après la fusion de D5 ; décision de l'utilisateur : la branche
  reste séparée de `dev` jusqu'au test du PC) : tous les textes visibles de Windows
  viennent de la table de `messages.rs` (menu, erreurs de Spotify, pourcentage de la
  bulle), dont les 15 noms de touches des raccourcis du menu, en français et en anglais
  (§6). Le test qui mesure les messages avec la police de la bulle Windows parcourt les
  deux langues. 303 tests verts sur le Mac ; CI : 293 tests verts sous Windows, installeur
  produit. À tester sur le PC : la langue lue (journal
  `language: … (system: …)`), les textes en français, et l'anglais si l'utilisateur
  accepte d'ajouter puis de retirer une langue d'affichage.
- Réglages (02/12/2026, après la fusion de D3 ; décision de l'utilisateur : brancher
  les parties Windows de D3 avant le test du PC) : couleur d'accent (`UISettings`),
  Spotify lancé (processus `Spotify.exe`), ligne Automatisation masquée (§7) ; noms des
  touches selon la disposition (`ToUnicodeEx`), dans les Réglages et dans le menu, et
  raccourcis enregistrés par la touche virtuelle que la touche physique donne dans la
  disposition courante (§7 *Raccourcis* : sans cela, un raccourci saisi sur la touche A
  d'un AZERTY se déclenchait sur Q) ; une seule liste de noms de touches, celle des
  Réglages, et Win en premier (choix de l'utilisateur) ; chemin de la clé `Run` entre
  guillemets. La barre de titre suit déjà le mode des applications, comme la page
  (Tauri) : rien à faire. 335 tests verts sur le Mac ; CI : 325 tests verts sous
  Windows, installeur produit (run 47075131918). À tester sur le PC : la liste
  « À tester » de D3 (mise en page, hauteur, saisie, AZERTY, lancement au démarrage,
  mémoire de WebView2, copier-coller, couleur d'accent).
- Nouveau nom (03/12/2026, après la fusion de F0) : les parties Windows s'appellent
  Tinydial : classes et titres des fenêtres cachées (`TINYDIAL_OSD`, `TINYDIAL_TRAY`…),
  `TINYDIAL_OSD_THEME`, clé `Run\Tinydial`, crochet de désinstallation
  (`%APPDATA%\Tinydial`), installeur `Tinydial_0.1.0_x64-setup.exe` ; aucun message de
  la bulle affiché sous Windows ne contient le nom. Le brief du PC fait passer de SCVC
  à Tinydial si SCVC a tourné sur le PC : Tinydial lancé une première fois, SCVC
  quitté, pour reprendre `%APPDATA%\SCVC` (§7), puis SCVC désinstallé. 343 tests verts
  sur le Mac ; CI : 333 tests verts sous Windows, installeur
  `Tinydial_0.1.0_x64-setup.exe` produit (run 47320934021).
- 🔄 **C1. OSD Windows** (§5) : fenêtre en couches, DPI par écran ; raccourcis et
  répétition (l'OS répète-t-il ?).
  - Écrit : `osd/windows.rs` (bulle Fluent, même mise en page et même défilement que le
    Mac), `osd/shadow.rs` (ombre, 5 tests), métriques `WINDOWS` et position au-dessus de
    la barre des tâches dans `osd/layout.rs` (5 tests), répétition aux réglages du
    clavier de Windows (1 test), `--osd-remote` sous Windows (thème forcé, fond blanc ou
    noir), outil d'essai `--osd-acrylic-spike`. Test des messages mesurés avec la police
    de la bulle (Windows, CI).
  - À tester sur le PC : tout l'affichage, les raccourcis, la répétition, l'acrylique.
- 🔄 **C2. App Spotify locale, Windows** : spike (SMTC, volume dans le mélangeur,
  « Précédent », Spotify Connect), puis implémentation. Depuis G1 : couper le son
  (`ISimpleAudioVolume::SetMute`), lecture aléatoire et répétition par SMTC, si Spotify
  les accepte (§4 *Couper le son, lecture aléatoire et répétition*) ; lignes à coche du
  menu, et une solution (ou rien) pour le curseur de volume (§6). Largeur du menu : sous
  Windows, « Titre – Artiste » élargit le menu natif ; le couper à une longueur fixe,
  comme sur Mac (§6 *Largeur du menu*).
  - Écrit : `spotify_win/` (§4 *App Spotify locale*), branché comme `spotify_mac` dans
    le contrôleur et le choix de la cible ; `--spotify-cli` commun (`spotify_cli.rs`).
  - À tester sur le PC : les points inconnus du §4.
- 🔄 **C3. Sonos sous Windows** : découverte et pare-feu.
  - Le backend est portable ; erreurs Winsock bénignes ignorées par SSDP ; pas de règle
    de pare-feu (§4 *Sonos*). À tester sur le PC : invite du pare-feu, cartes réseau
    multiples.
- 🔄 **C4. Packaging Windows** : installeur NSIS sur une machine propre, SmartScreen,
  WebView2 ; mesure de la mémoire (§2).
  - Écrit : WebView2 et langues de l'installeur, suppression des données à la
    désinstallation (§8).
  - Après la fusion de D2 (01/12/2026, décision de l'utilisateur : tout tester en une
    fois sur le PC) : menu Windows avec icônes Segoe Fluent, raccourcis
    « Ctrl+Alt+Maj+→ », ouverture à jour (`tray/windows.rs`, `tray/windows_menu.rs`,
    4 tests) ; icône qui montre le volume, triangle orange à la place de la pastille P1
    (`tray/windows_icon.rs`, 6 tests ; bandes de PNG à la place des 24 anciens PNG) ;
    veille, réveil, verrouillage et réseau (`system/windows.rs`, 2 tests) ;
    `--tray-remote` sous Windows (sans `open`). 294 tests verts sur le Mac, 284 sous
    Windows par la CI (run 46717964245, installeur construit).
  - À tester sur le PC : installation, SmartScreen, mémoire, désinstallation ; menu
    (icônes, mode sombre, raccourcis, ouverture à jour), icône du volume et triangle,
    veille, verrouillage et réseau.
- ✅ **C6. Mises à jour sous Windows** (§8 *Releases*, suite de G3) : vérification,
  téléchargement, installation par l'installeur NSIS et relance, comme sur macOS.
  *Terminé quand* une mise à jour d'une version à la suivante marche de bout en bout sur
  le PC, réglages gardés.
  - Code (13/12/2026, branche `windows-updates`) : plugin et TLS aws-lc-rs sous
    `cfg(any(macos, windows))` ; `updates.rs` commun aux deux systèmes (installation et
    relance propres à chacun, §8) ; ligne du menu Windows qui suit `UpdatesLine` (texte,
    grisée, icône grisée) ; interrupteur des Réglages réaffiché ; limite du README
    retirée. Depuis le Mac, `cargo xwin check` compile aws-lc-sys (clang-cl et SDK de
    xwin) : la solution cherchée en G3 (§2, CLAUDE.md). 427 tests sur le Mac.
  - CI vérifiée à la lecture : le build Windows publie le `.exe` et son `.exe.sig`
    (`createUpdaterArtifacts`), le job `release` écrit l'entrée `windows-x86_64` avec
    l'URL de l'installeur et contrôle la version signée, comme pour macOS.
  - Essai de bout en bout (13/12/2026, PC de l'utilisateur, Windows 11) : installeurs
    0.1.1 et 0.1.2 construits sur le PC (`--config` : version, endpoint
    `http://127.0.0.1:18457/latest.json`, `dangerousInsecureTransportProtocol`), signés
    sur le Mac (`tauri signer sign --app-version`, la clé ne quitte pas le Mac),
    `latest.json` servi sur le PC :
    - 0.1.1 installée par-dessus la 0.1.0 (`/S`) : réglages identiques (SHA-256) ;
    - 0.1.2 annoncée comme 0.1.3 : **refusée** à la vérification automatique
      (`SignedVersionMismatch`), rien d'installé ;
    - interrupteur « Check for updates automatically » vu dans Réglages → Général ;
    - « Check for Updates… » : 0.1.2 téléchargée et vérifiée (2,3 Mo, 6 ms), bulle
      « prête » ; « Install Version 0.1.2 and Relaunch » : fenêtre de progression,
      nouvelle instance **1,6 s** après le clic, **une seule**, **une seule icône**
      (vu par l'utilisateur) ; version 0.1.2 dans « Applications », réglages
      identiques (SHA-256), clé `Run` gardée, Sonos trouvées ; 1 min plus tard,
      « 0.1.2 is the latest ».
    - Trouvé : le dossier `%TEMP%\Tinydial-0.1.2-updater-…` restait (le processus
      finit pendant que l'installeur tourne) → effacé au lancement suivant.
  - Non vérifié : la signature par la CI (au premier run, avec les secrets) ; un proxy
    système (non géré, comme sur macOS).
- ✅ **C7. Triangle de l'icône sous Windows** (§6 *Icône*) : vérifier sur le PC la règle
  du 07/12/2026 et mettre la spec au clair (une note disait l'icône de Windows fixe).
  *Terminé quand* le PC montre le triangle dans les cas de la règle, et seulement eux.
  - L'icône de Windows n'a jamais été fixe : elle suit `icon_choice` depuis D2
    (`tray/windows_icon.rs`) ; la note était périmée. États simulés vérifiés en C
    (12/12/2026, `--tray-remote`, `.claude/windows-test-results.md`).
  - Vrais états sur le PC (13/12/2026, Sonos coupées dans une config temporaire,
    journal `tray icon:`) : Spotify ouvert en pause : pas de triangle, bulle active ou
    coupée ; Lecture aléatoire refusée par le Spotify du PC : triangle avec la bulle
    coupée, pas de triangle avec la bulle active ; Spotify quitté (geste de
    l'utilisateur) : triangle, vu par l'utilisateur, à la relecture déclenchée par le
    clic sur l'icône (la relecture périodique, 60 s en pause, l'aurait posé un peu plus
    tard : §6 *Rafraîchissement*).
- ✅ **C8. Spotify lancé ou quitté, vu tout de suite** (décision de l'utilisateur,
  13/12/2026 ; §6 *Rafraîchissement*), macOS et Windows. *Terminé quand* l'utilisateur
  quitte Spotify et que le triangle ou la nouvelle cible apparaît en moins d'une
  seconde, sans clic, sur le Mac et sur le PC.
  - Code (branche `spotify-quit`) : `SystemEvent::SpotifyStarted` et `SpotifyQuit`
    (`system/macos.rs` : `NSWorkspace` ; `system/windows.rs` et `spotify_win/smtc.rs` :
    `SessionsChanged` sur un fil qui garde le gestionnaire, message posté à la fenêtre
    cachée seulement quand la présence de Spotify change) ; le contrôleur relit les
    lecteurs (`refresh_after_change`), ou relira après la lecture en cours (y compris
    celle d'une action). 2 tests du contrôleur ; 429 tests sur le Mac, 408 sur le PC ;
    `cargo xwin check` sans avertissement.
  - Mac (13/12/2026, version de dev, Sonos actives) : Spotify quitté → notification à
    15:51:18.843, icône et cible (Arc Ultra) à 18.940, **97 ms**, sans clic (vu par
    l'utilisateur). Spotify lancé → relecture aussitôt (« Spotify not playing ») ; le
    titre lancé ensuite n'est vu qu'au clic (début de lecture alors non signalé : C9).
  - PC (13/12/2026, version de dev, Sonos coupées dans une config temporaire) :
    Spotify quitté → `SpotifyQuit` puis triangle **2 ms** après l'événement, « tout de
    suite » pour l'utilisateur ; Spotify rouvert → `SpotifyStarted` à l'apparition de
    sa session média, triangle retiré, sans clic.
- ✅ **C9. Début et fin de lecture de Spotify, vus tout de suite** (décision de
  l'utilisateur, 13/12/2026 ; §6 *Rafraîchissement*, §1 règle 1), macOS et Windows.
  *Terminé quand* lancer ou mettre en pause un titre dans Spotify met l'icône et la
  cible à jour sans clic, sans clignoter, et que la pause, télé éteinte, laisse la
  cible sur Spotify, sur le Mac et sur le PC.
  - Code : `SystemEvent::SpotifyPlaybackChanged` (`system/macos.rs` : notification
    distribuée ; `spotify_win/smtc.rs` : `PlaybackInfoChanged` suivi sur la session de
    Spotify) ; contrôleur : seconde lecture (`SPOTIFY_SETTLE`, 1 s), lecture différée
    au lancement (`SPOTIFY_STARTUP`, 1,5 s), vue du tray retenue pendant la lecture du
    volume d'une nouvelle cible ; Sonos : `tv_has_sound` (`GetZoneInfo`),
    `GroupSource::SilentInput` ; polling à 15 s pour un groupe sur une entrée.
    431 tests sur le Mac ; `cargo xwin check` sans avertissement. CI (run
    49130437559, 13/12/2026) : **410 tests Windows verts** ; installeur Windows construit
    et signé une fois les secrets posés ; build macOS en échec à la signature (identité
    introuvable, voir G3 *Clés*), corrigé dans la CI : run 49147646486 vert.
  - Essai `HTAudioIn` sur l'Arc Ultra (13/12/2026) : télé éteinte 33554494 (deux
    lectures), télé allumée avec du son 33554490 ; `GetTransportInfo` dit `PLAYING`
    dans les deux cas.
  - PC (13/12/2026, version de dev, Sonos actives) : premier essai, la lecture lancée
    a bien changé la cible, mais le volume de Spotify n'était pas encore lisible
    (« no audio session ») : icône sans volume, vu par l'utilisateur, d'où la seconde
    lecture. Pause → la cible passait à l'Arc, télé éteinte (remarque de
    l'utilisateur, d'où la règle `HTAudioIn`). Après : télé éteinte, cible Spotify à
    45 % en lecture comme en pause ; télé allumée avec du son, Volume ± va à l'Arc
    (règle 1) ; télé éteinte ensuite, retour sur Spotify à la lecture suivante, 14 s
    plus tard, sans geste (vu par l'utilisateur).
  - Mac (13/12/2026, version de dev) : Spotify ouvert → cible Spotify ; lecture et
    pause → la cible reste Spotify ; quitté → la One en pause (l'Arc, télé éteinte,
    n'est plus prise). L'icône clignotait (« sans volume », puis 0 %, puis le volume) :
    corrigé par la lecture différée et la vue retenue. Ensuite, un seul changement par
    geste, vu par l'utilisateur : ouverture → Spotify 38 % 1,7 s après le lancement ;
    lecture et pause → rien ne change ; quitté → la One 12 % en 0,6 s.
- ✅ **C10. Une touche seule comme raccourci sous Windows** (§7 *Modificateurs*,
  décision de l'utilisateur du 05/12/2026, jamais écrite pour Windows). Vu sur le PC
  le 18/12/2026 : F24 seule refusée (« Ajoutez Ctrl, Alt ou Win ») depuis un clavier
  programmable. *Terminé quand* les Réglages du PC gardent F24 (Volume +) et F23
  (Volume −) seules, et que ces touches font bouger le volume.
  - Code (branche `windows-bare-keys`) : `CaptureError::NeedsModifier` et son message
    retirés ; l'aide des Réglages Windows cite « une touche seule comme F24 ». Test :
    F13 à F24 seules saisies et gardées sous Windows. 431 tests sur le Mac ;
    `cargo xwin check` sans avertissement.
  - PC (27/12/2026, installeur de la branche par-dessus la 1.0.0, réglages gardés) :
    F24 et F23 seules gardées par les Réglages (« registered » dans le journal), et
    elles font bouger le volume de Spotify (vu par l'utilisateur). F13, F14 et F15
    seules aussi (Couper le son, Lecture aléatoire, Répétition).
  - Molette sans crans (clavier programmable) : « pas smooth, si je vais trop vite ça
    déconne ». Mesure (crochet clavier de bas niveau, journal en debug) : tour lent,
    5 frappes de F24 environ 100 ms apart, 5 pas reçus ; tour rapide, 13 frappes de F23
    en 450 ms, **2 pas reçus**. Cause et correctif : §4 *Volume ±*, *Molette*.
    Après le correctif (commit suivant, même essai) : **113 frappes sur 113 reçues**
    (51 F24, 62 F23), « fluide » pour l'utilisateur. Volume de Spotify remis à 55 %.
- ✅ **C11. Plantage à l'arrêt de Windows** (vu sur le PC le 27/12/2026, 21:41, en
  lançant une mise à jour de Windows puis l'arrêt du PC) : boîte « tinydial.exe -
  Application Error », exception 0xC000000D (STATUS_INVALID_PARAMETER) dans ntdll ;
  la boîte bloquait l'arrêt (Winlogon 4004 à 21:42:12). *Terminé quand* un arrêt de
  session (le Gestionnaire de redémarrage, comme une mise à jour) ferme Tinydial sans
  boîte d'erreur, alors que la bulle a déjà été affichée.
  - Pile (vidage complet du processus, symboles de Microsoft) : tao reçoit
    `WM_ENDSESSION` et appelle `std::process::exit(0)` depuis la procédure de fenêtre ;
    `RtlExitUserProcess` tue les autres threads puis détruit les variables par thread
    du thread principal (`RtlpFlsDataCleanup`) ; une fabrique Direct2D libérée là
    détruit son appareil D3D11 WARP, qui vide ses tâches sur son pool de threads déjà
    mort (`Task::ScheduleTask` → `TppRaiseInvalidParameter`). Levée pendant un rappel
    de fenêtre, l'exception est fatale. Le journal ne montre rien.
  - Correctif : les deux variables par thread qui tiennent une fabrique Direct2D sont
    enveloppées dans `ManuallyDrop`, jamais détruites à la sortie (Windows libère
    tout) : celle de l'OSD (`osd/windows.rs`) et celle du menu (`tray/windows.rs`,
    son `Painter` dessine les icônes). Les autres variables par thread du thread
    principal ne tiennent ni Direct2D ni D3D ; celle des contrôles média vit sur des
    threads MTA, détruite à leur fin normale. 431 tests sur le Mac ; `cargo xwin
    check` sans avertissement. Pas de test unitaire : seule la sortie du processus
    déclenche le défaut.
  - Essai sur le PC (27/12/2026) : Tinydial lancé avec `--dev-actions "vol+ vol-"`
    (bulle affichée ; Arc Ultra 25 → 30 → 25 %), puis `RmShutdown` du Gestionnaire de
    redémarrage sur `tinydial.exe`. Version installée (7ba10e8) : plantage reproduit,
    même exception, même adresse (`ntdll.dll+0x75427`). Avec le correctif de l'OSD
    seul : **toujours le plantage** (la fabrique du menu). Avec les deux : fermeture en
    25 ms, aucune « Application Error ». Puis arrêt réel du PC (`shutdown /s`, mise à
    jour en attente) avec ce build lancé ; à vérifier au rallumage : aucune
    « Application Error » de tinydial.exe dans le journal Application.
- ⏳ **C5. Journée d'usage réel** (reportée de B5) : une journée de pilotage au quotidien
  sur le PC Windows de l'utilisateur, problèmes notés et corrigés.

### Jalon D — Design + interface
*Livrable* : l'app complète, utilisable sans toucher au TOML.
- ✅ **D1. Passe design** : maquettes à valider avec l'utilisateur pour l'OSD final,
  l'icône du tray et sa pastille, le menu, la fenêtre Réglages et l'icône de l'app.
  - Avancée le 28/11/2026, en parallèle du jalon B (décision de l'utilisateur), et
    élargie au **design system et à la direction artistique** : palette (clair et
    sombre), typographie système, style d'icônes, espacements, règles de mouvement,
    pistes de logo. Branche `milestone-d-design`. Le logo et les icônes ne reprennent
    aucun code visuel de Spotify ni de Sonos.
  - Intentions de l'utilisateur (28/11/2026), à traduire en maquettes :
    - ambiance **native et invisible**, « comme si Apple l'avait fait » : matériaux
      et couleurs du système ;
    - OSD **juste sous l'encoche** (en haut au centre de l'écran ; sous la barre des
      menus sur un écran sans encoche), en petite bulle **détachée en verre dépoli**.
      Cela remplacera la position centre-bas du §5 une fois les maquettes validées ;
    - logo évoquant un **raccourci clavier** et/ou un **bouton rotatif** de volume ;
    - pas de couleur propre : **couleur d'accent du système**, et gris système.
  - Itération 1 (page HTML locale, 28/11/2026). Choix de l'utilisateur (29/11/2026) :
    - OSD **DA-A** : capsule en **verre Liquid Glass natif** de macOS 26 (transparence,
      reflets, réfraction du fond), flou classique sur macOS 13 à 15 ;
    - **G-2** : titre et artiste sur deux lignes, capsule de **largeur fixe**, un texte
      trop long **défile** au lieu d'élargir la bulle ;
    - bulle volume **sans le nom de la cible** par défaut, avec une **option** dans les
      Réglages pour l'afficher ;
    - Windows **W-1** : OSD en bas au centre, au-dessus de la barre des tâches ;
    - logo **Logo-2** (molette vue de dessus), icône du tray **Tray-2b** (molette
      pleine), pastille d'erreur **P1** (monochrome, l'icône reste « template ») ;
    - menu **Menu-C** (rangée ⏮ ⏯ ⏭, menu AppKit) avec les icônes SF Symbols du
      Menu-A sur les autres entrées ;
    - Réglages **R-1** (onglets dans la barre d'outils) ;
    - « Réduire les animations » **M-2** : fondu seul.
  - Itération 2 (29/11/2026), maquettes précisées avec ces choix. Choix de
    l'utilisateur :
    - verre **V-1** (style `.regular` de `NSGlassEffectView`) ;
    - largeur de la bulle **280 pt** et vitesse de défilement **35 pt/s** par défaut,
      toutes deux **réglables** par l'utilisateur (§7) ;
    - pauses de 1 s au début et à la fin du défilement, fondu de 12 pt, bulle de titre
      3 s (prolongée le temps du défilement), erreur 3 s ;
    - « Réduire les animations » **RM-2** : début puis fin du texte, en fondu.
  - Itération 3 (29/11/2026) : valeurs appliquées aux maquettes, et §5, §6, §7 et §8
    écrits avec ces choix. Choix de l'utilisateur :
    - **E-1** : messages d'erreur courts (2 lignes à 280 pt), message de permission
      Automatisation réécrit, le détail dans le menu ;
    - **A-1** : la vraie bulle à l'écran sert d'aperçu quand on règle la largeur ou la
      vitesse ;
    - **B-1** : largeur de 260 à 400 pt par crans de 20, vitesse de 20 à 60 pt/s par
      crans de 5 ;
    - exigence ajoutée : la transparence de la bulle suit le réglage « Liquid Glass » du
      système (Réglages Système → Apparence) et « Réduire la transparence », sans réglage
      propre à SCVC (§5). À vérifier à l'écran au spike du début de l'implémentation.
  - Maquettes validées le 29/11/2026 : §5, §6, §7 et §8 décrivent le design retenu.
    Réalisation (choix de l'utilisateur) : la bulle et les icônes en D4, le menu en D2,
    les Réglages en D3, la partie Windows au jalon C.
  - Page de revue : `design/review/out/index.html`, générée par
    `design/review/build.py` (sources dans `design/review/`, branche
    `milestone-d-design`, worktree `SCVC-milestone-d`).
- ✅ **D4. OSD final et icônes** (§5, §6 *Icône*, §8), avant D3 :
  - spike au début : `NSGlassEffectView` dans le panneau OSD, et transparence du
    système (captures avec le curseur « Liquid Glass » aux deux extrémités, « Réduire la
    transparence », « Augmenter le contraste ») ;
  - bulle finale : position sous l'encoche, verre, largeur fixe, deux lignes,
    défilement, durées, nom du lecteur en option, messages courts et test qui borne leur
    longueur, clés `osd_width`, `osd_scroll_speed` et `osd_show_player`, fonction
    d'aperçu pour les Réglages ;
  - icône du tray (Tray-2b, pastille P1) et icône de l'app (Logo-2).
  - *Terminé* : captures validées (clair et sombre, avec et sans encoche, curseur
    « Liquid Glass » aux deux extrémités, « Réduire la transparence », « Réduire les
    animations »), défilement filmé et mesuré, icônes en place.
  - Ordre décidé par l'utilisateur le 29/11/2026 : D4, puis le jalon C.
  - ✅ Fait les 29 et 30/11/2026 (branche `milestone-d-design`, rapport `D4-REPORT.md`) :
    - **spike** (validé par l'utilisateur) : `NSGlassEffectView` `.regular` sans teinte
      dans le panneau non activant, au-dessus des apps et d'une app en plein écran.
      Comparé à un vrai menu système posé à côté, sur fond blanc, noir et photo : la
      bulle suit le curseur « Liquid Glass » (0 et 1), « Réduire la transparence » et
      « Augmenter le contraste » comme le menu, en direct. Le repli prévu (lire le
      réglage, fond opaque) est inutile. Ne pas forcer l'apparence de la bulle seule
      (grise et peu lisible) : elle suit celle du système ;
    - bulle finale (§5) : verre ou repli, 6 pt sous l'encoche, largeur fixe,
      deux lignes, défilement, durées, nom du lecteur en option, accent et « Réduire
      les animations » relus à chaque affichage, messages courts (`messages.rs`, le
      message de permission réécrit) et test qui les mesure avec la police du système
      (2 lignes à 280 pt, 3 à 260 pt) ; clés `osd_width`, `osd_scroll_speed`,
      `osd_show_player` ; aperçu `osd::preview` pour D3 (outil `--osd-preview`) ;
      outil de captures `--osd-remote` ;
    - mesures (films `screencapture -V`, analyse image par image) : défilement à
      35,02 pt/s (écart ≤ 0,7 pt), départ après 0,97 s, fin de pause ≈ 1,1 s ; 60 pt/s
      mesuré à 60,00 ; 20 pt/s relevé à 31,2 pour tenir en 5 s ; barre de volume 2 à
      4 px par image ;
    - rendu du texte (30/11/2026) : le titre sortait plus pâle qu'un vrai libellé en
      clair, à cause du masque des fondus. Remplacé par des bandes (§5, « Réglages
      validés par D4 ») : identique au pixel près ;
    - captures de la bulle finale (30/11/2026, chaque réglage changé à la main par
      l'utilisateur, puis remis) : clair avec le curseur « Liquid Glass » à 0 et à 1,
      sombre à 1 et à 0,15 (position d'origine), premier affichage juste après le
      passage en sombre (identique au suivant), « Réduire la transparence » (texte
      identique à un vrai libellé). Comparée à un vrai menu système : même teinte à
      quelques niveaux de gris près ;
    - « Réduire les animations », filmé : entrée en fondu sans mouvement, titre long
      remplacé par sa fin en fondu (0,4 s) au lieu de défiler, bulle 3 s, barre de
      volume sans animation ;
    - icônes : tray Tray-2b *template* (PNG 18 et 36 px, la 36 px chargée), pastille
      P1 prête pour D2 ; icône de l'app Logo-2 (`.icns` par `tauri icon`, `.ico`
      depuis la version Windows). Dans le Finder, macOS 27 l'affiche telle quelle, sans
      plaque ; une seule variante (claire). Vérifiées dans la barre des menus et dans le
      Finder (vues en icônes et en liste) ;
    - non testé ici : écran sans encoche (pas d'écran externe ; la position est
      couverte par un test), macOS 26 (le repli des macOS 13 à 15, vu seulement en
      forçant `SCVC_OSD_NO_GLASS=1` sur macOS 27, est retiré en A2) ;
    - 247 tests verts.
    - validé par l'utilisateur le 30/11/2026 : captures (page locale) et les deux écarts
      au §5 (pas d'échelle à l'entrée ; bulle de volume prolongée quand le nom du lecteur
      défile).
- ✅ **D2. Menu du tray dynamique** (§6) : polling adaptatif, veille et réveil, pastille
  d'erreur, cible courante. Menu du design D1 : rangée ⏮ ⏯ ⏭ (spike du menu palette au
  début), icônes SF Symbols, infobulles, états grisés, repli macOS 13, nouvelles
  variantes de l'en-tête. Icône du tray qui montre le volume (§6 *Icône*, ajoutée le
  30/11/2026) : 11 images *template* par taille, avec et sans pastille.
  - Fait les 30/11 et 01/12/2026 (branche `milestone-d-design`, rapport
    `D2-REPORT.md`), macOS 27.2.
  - **Spike du menu palette** : la rangée (`NSMenu.presentationStyle = .palette` en
    sous-menu) s'affiche bien en ligne dans le menu du `NSStatusItem`, grisée par
    `setEnabled(false)`, et un clic part et ferme le menu ; mais **macOS n'affiche jamais
    l'infobulle** d'un bouton de la rangée (survol de 13 s par l'utilisateur). Une ligne
    d'aide qui suit le survol (`menu:willHighlightItem:`) marche, jugée laide. Choix de
    l'utilisateur : trois lignes avec le raccourci à droite (§6). Autre constat :
    **macOS 27 masque les images des lignes de menu**, même dans une app Swift minimale
    (`preferredImageVisibility`, API 27.0) ; choix : suivre le système, sauf l'alerte
    orange.
  - Menu AppKit dans le `NSMenu` d'un menu muda vide (le trait `ContextMenu` de muda est
    scellé) ; mises à jour par la file principale de GCD : les événements de Tauri
    attendent la fermeture du menu (vérifié : sans GCD, le menu ouvert restait à
    l'ancien volume). Windows : menu Tauri avec les mêmes lignes (compilé, non testé).
  - État vivant (`player/controller.rs`, `system/`) : lecture `Status` de la cible
    (état, titre, volume), polling 15 s / 60 s / 5 min, veille et verrouillage
    (`NSWorkspace`, `com.apple.screenIsLocked`), réveil et changement de réseau
    (`SCDynamicStore`, 2 s de stabilisation) qui relancent la découverte Sonos, lignes
    de permission Automatisation et Réseau local.
  - Icône : 12 images (sans volume, 0 à 100 %) en 18 et 36 px, triangle orange dessiné à
    la place de la molette en cas d'erreur avec l'OSD désactivé (choix de l'utilisateur,
    au lieu de la pastille P1).
  - Vérifié à l'écran (outil `--tray-remote`) : menu dans toutes ses variantes en clair,
    quatre en sombre ; mise à jour du menu ouvert ; icône dans la vraie barre des menus à
    chaque volume et en erreur, en clair et en sombre (arc de l'icône d'erreur au même
    gris que les icônes *template* : 32 sur fond clair) ; « ⌃⌥⌘ Espace » en français ;
    menu réel avec l'app Spotify du Mac (en pause, 80 %). 270 tests verts.
  - Validé par l'utilisateur le 01/12/2026 (page locale), puis essayé en vrai avec
    l'app Spotify : Pause, Précédent (« Début du morceau »), Lecture, Suivant depuis le
    menu, le nouveau titre dans le menu. L'essai a montré un clignotement à
    l'ouverture (le menu changeait ligne par ligne) : corrigé, le menu attend sa
    lecture (§6), puis réessayé : OK.
  - Non testé ici : macOS 26 (images des lignes), écran non Retina, Windows.
  - **Essayé chez l'utilisateur avec les Sonos** (Arc Ultra et One, du 05 au 08/12/2026,
    branche `sonos-checks`, rapport `SONOS-REPORT.md`). Tout est conforme :
    - menu et icône pendant la lecture, sur une enceinte puis sur le groupe « Arc Ultra +
      One » : titre, lecteur, volume, curseur et coches justes ;
    - volume changé hors de Tinydial (comme le ferait l'app Sonos) : lu au relevé
      suivant, 1,4 s après ;
    - entrée TV : Précédent, Lecture, Suivant, Lecture aléatoire et Répétition grisés ;
    - **Wi-Fi coupé puis rallumé** (08/12, version de `f38fd3a`, geste de l'utilisateur
      dans le Centre de contrôle) :
      - à la coupure, découverte 2,0 s après, en échec (« Network is unreachable »).
        Les groupes connus sont gardés, sans ligne « Erreur : » ni triangle ;
      - au retour, découverte **2,0 s après le dernier changement** : Sonos retrouvées
        en 27 ms par l'enceinte connue, puis lecteurs relus ;
    - **veille du Mac** (08/12) :
      - au réveil, la découverte part dans la même milliseconde et retrouve les Sonos en
        385 ms. Les lecteurs sont relus 0,6 s après le réveil ;
      - au déverrouillage, relecture immédiate ;
      - aucun relevé périodique pendant la veille. Mais pendant les réveils partiels du
        Mac (Power Nap), chaque changement de réseau relançait la découverte et la
        lecture des lecteurs, sans effet visible. Choix de l'utilisateur (08/12) : les
        ignorer. Ces changements de réseau et les nouveaux essais de découverte
        attendent maintenant le réveil (§6), commit `44cf021`, avec un test du
        contrôleur (348 tests) ;
      - vérifié le 12/12 avec cette version installée, sur une veille de 2 min 22 s :
        deux réveils partiels (4 puis 5 changements de réseau) sans découverte ni
        lecture. Au réveil, Sonos retrouvées en 342 ms ;
    - redémarrage du Mac (05/12) : relance à l'ouverture de session, Sonos trouvées au
      3e essai (après 5 puis 15 s) ;
    - permission Réseau local : accordée sans invite visible, la découverte trouve les
      Sonos.
- ✅ **D5. Langues** (§1 *Langues*), avant D3 : tous les textes visibles (bulle, menu,
  messages d'erreur, journal exclu) dans un seul mécanisme de traduction, français et
  anglais ; langue lue au lancement (macOS : langues préférées ; Windows : langue de
  l'interface) ; `CFBundleLocalizations` avec `fr` et `en` (les noms des touches d'AppKit,
  « Espace » / « Space », suivent) ; installeur NSIS dans les deux langues ; test qui
  vérifie que chaque texte existe dans les deux langues et que les messages de la bulle
  tiennent aussi en anglais (§5). D3 écrit ensuite les Réglages directement dans les deux
  langues.
  - *Terminé* : captures de la bulle et du menu dans les deux langues, système passé en
    anglais puis remis en français.
  - ✅ Fait les 01 et 02/12/2026 (branche `milestone-d-design`, rapport `D5-REPORT.md`),
    macOS 27.2 :
    - mécanisme (choix de l'utilisateur) : **table maison** dans `messages.rs`, une macro
      qui déclare chaque texte avec son français et son anglais côte à côte (`Text`,
      `Text::get`, `Text::fill` pour les `{variables}`) ; aucune dépendance. 29 textes :
      8 messages d'erreur de la bulle, 5 autres textes de la bulle (dont le pourcentage et
      le titre de l'aperçu), 13 du menu, le titre de la fenêtre Réglages, les 2 demandes
      d'autorisation de macOS ;
    - règle de langue (choix de l'utilisateur) : celle d'Apple (§1 *Langues*).
      Vérifié sur le binaire avec `-AppleLanguages` : `(en)` → anglais, `(de,fr)` →
      français, `(de)` → anglais, `(fr-CA,en)` → français. Le choix est noté au journal
      au lancement (`language: fr (system: fr)`). Windows : écrit, compilé
      (`cargo check --target x86_64-pc-windows-msvc`), non testé ;
    - `Info.plist` : `CFBundleLocalizations` `en` et `fr`, `CFBundleDevelopmentRegion`
      passé de `fr` à **`en`** (la langue de repli, anglais sinon) ; demandes
      d'autorisation en anglais dans `Info.plist`, traduites par
      `macos/<langue>.lproj/InfoPlist.strings`, copiés dans le bundle par
      `bundle.macOS.files` (vérifié dans le `.app` construit : français pour `(fr)` et
      `(de,fr)`, anglais pour `(en)` et `(de)`) ;
    - traductions validées par l'utilisateur le 02/12/2026 (page locale), dont : la
      bulle dit l'état en anglais (« Playing », « Paused »), le menu l'action (« Play »,
      « Pause ») ; « Can't reach Sonos » ; « Check for Updates » ; « Quit » ; espace
      fine insécable aussi dans le « 45 % » du menu français (comme la bulle) ;
    - tests : chaque texte non vide dans les deux langues, mêmes `{variables}`, clés
      uniques, règle de langue, liste des langues de Windows, demandes d'autorisation
      identiques à la table, messages de la bulle mesurés avec la police du système dans
      les deux langues (2 lignes à 280 pt, 3 à 260 pt : en anglais, tous tiennent en 2
      lignes, même à 260 pt). 279 tests verts ;
    - captures regardées : les 18 bulles (`--osd-remote`, nouvelles commandes `next`,
      `previous`, `error CLÉ`) et les 9 variantes du menu (`--tray-remote`), en
      français et en anglais (« ⌃⌥⌘ Space » écrit par AppKit). L'anglais a été forcé
      pour SCVC seul par l'argument `-AppleLanguages '(en)'` : rien n'a changé dans le
      système, rien à remettre ;
    - installeur NSIS en français et en anglais : fait par le jalon C (sa branche) ;
    - non testé ici : Windows (langue lue, menu de repli), macOS 26.
- ✅ **D3. Fenêtre Réglages** (§7) : lecteurs, capture des raccourcis, options,
  lancement au démarrage, réinitialisation. Décider ici si les Réglages tournent dans un
  processus séparé (§2). Design D1 : onglets dans la barre d'outils, groupe « Bulle »
  (curseurs de largeur et de vitesse, aperçu par la vraie bulle de D4).
  Textes (D5) : chacun écrit en français et en anglais dans la table de `messages.rs` ;
  la webview les reçoit par `invoke("texts")` (`{ lang, texts }`, §7).
  - Écarté le 28/11/2026 : **GPUI** (framework UI de Zed) à la place de la webview. Il
    est encore avant la 1.0 (changements cassants fréquents), lié à Zed et peu documenté.
    Il possède sa propre boucle d'événements (`Application::run`), donc il est
    incompatible avec Tauri dans le même processus. Sa seule utilité possible serait une
    fenêtre Réglages en processus séparé, sans WebKit.
  - ✅ Fait le 02/12/2026 (branche `milestone-d-design`, rapport `D3-REPORT.md`),
    macOS 27.2 :
    - choix de l'utilisateur : fenêtre **dans l'app** (§2) ; onglet Mode API **visible,
      « bientôt »** (§7) ; lancement au démarrage par **`SMAppService`** (crate
      `auto-launch`, §2 et §7) ;
    - quatre onglets (Lecteurs, Mode API, Raccourcis, Général), mise en page macOS
      (onglets dans la barre d'outils) et Windows (volet de navigation), clair et
      sombre, couleur d'accent du système. La hauteur suit l'onglet sous macOS (haut
      fixe) ; sous Windows, celle du plus haut onglet. 98 textes nouveaux dans
      `messages.rs`, l'anglais validé par l'utilisateur le 02/12/2026 (page locale) ;
    - saisie par touche physique (`KeyboardEvent.code`), tous les raccourcis suspendus
      pendant la saisie (et rétablis si la fenêtre perd le focus) ; ⌘ ou ⌃ exigé sous
      macOS, Ctrl, Alt ou Win sous Windows ; conflit entre actions ; refus de l'OS avec
      retour à l'ancien raccourci ; noms des touches selon la disposition, dans les
      Réglages et dans le menu (`UCKeyTranslate`) ;
    - Sonos activé ou coupé sans redémarrer ; permission Automatisation lue sans rien
      demander (`AEDeterminePermissionToAutomateTarget`) ;
    - lancement au démarrage : activé après la première action réussie, seulement depuis
      Applications (sous Windows, jamais depuis le dossier `target` de Cargo), état de
      l'OS réconcilié au lancement ;
    - pièges Tauri : `prevent_exit`, menu Édition masqué (⌘C/V/X/A/Z, ⌘W ferme la
      fenêtre), activation de l'app à l'ouverture ;
    - essai de l'utilisateur (liste de gestes) : ouverture, onglets, conflit
      (« Déjà utilisé par « Volume + » »), touche A d'un clavier AZERTY, ✕, valeurs par
      défaut, curseur de largeur et aperçu. Deux défauts trouvés et corrigés : le menu
      écrivait ⌃⌥Q au lieu de ⌃⌥A, et la couleur d'accent du système ne s'appliquait
      pas ;
    - mémoire mesurée (§2) : 20 Mo au repos, comme sans D3 ; ~39 Mo après une
      ouverture ;
    - captures regardées : les quatre onglets en clair et en sombre, en français et en
      anglais, et la mise en page Windows (variante forcée sur le Mac) ;
    - tests : `apply`, `bubble_is_default`, problèmes de saisie et de refus, vues des
      raccourcis, placement de la fenêtre, `reconcile`, `turn_on_after_success`,
      `in_applications`, `cargo_build`, noms des touches et équivalents du menu selon la
      disposition, Sonos coupé puis rallumé dans le contrôleur. 308 tests verts ;
      `cargo check --target x86_64-pc-windows-msvc` passe ;
    - non testé : le lancement au démarrage (il faut une app installée dans
      Applications), la permission Automatisation refusée, Windows (à brancher et tester
      au jalon C : accent, état de Spotify, noms des touches, clé `Run`, WebView2) ;
    - limite : un raccourci gardé par une autre app (⌘Espace de Raycast) ne peut pas
      être saisi (§7).
- ✅ **D6. Écran de la bulle** (§5 *Affichage*, décision de l'utilisateur, 08/12/2026) :
  la bulle s'affiche sur l'écran où le système affiche sa propre bulle de volume, et non
  plus sur celui de la souris. macOS : l'écran de la fenêtre active. Windows : l'écran
  principal (relevé en C). *Terminé quand* la bulle et celle du système
  apparaissent sur le même écran, avec deux écrans, la souris sur l'un et la fenêtre
  active sur l'autre, sur Mac et sur Windows.
  - macOS ✅ (12/12/2026, deux écrans : grand écran à gauche avec la barre des menus
    principale, MacBook à droite) : `NSScreen.mainScreen` comparé, par une sonde, à
    l'écran de la fenêtre au premier plan et à celui de la souris. Essais de
    l'utilisateur, app de dev : fenêtre active sur le grand écran et souris sur le
    MacBook, ⌃⌥⌘↑ puis Volume + : les deux bulles sur le grand écran ; Bureau du MacBook
    cliqué (aucune fenêtre) et souris sur le grand écran, ⌃⌥⌘↓ puis Volume − : les deux
    sur le MacBook. Le journal donne l'écran de chaque bulle (`osd: on the screen at`).
  - Windows ✅ (12/12/2026, PC de l'utilisateur, deux écrans, principal à gauche) :
    `MonitorFromPoint((0, 0), MONITOR_DEFAULTTOPRIMARY)`. Fenêtre active et souris sur
    l'écran de droite, Ctrl+Alt+Maj+↑ puis Volume + : les deux bulles sur l'écran de
    gauche (`shown at (796, 956)`). 399 tests verts sur le PC (un test de Réglages
    attendait le texte du Mac pour une touche média : corrigé).
  - Retouches des essais de C, dans la même tâche : entrée TV derrière Spotify (§1,
    règle 1) ; ordre des onglets des Réglages (§7) ; lignes d'alerte du menu du Mac à
    la largeur du menu, textes raccourcis (§6 *Largeur du menu*) ; « Ouvrir le journal »
    retiré du menu (§8). App installée sur le Mac (12/12/2026) : menu, survol des lignes
    d'alerte et ordre des onglets validés par l'utilisateur.
  - Correctif (13/12/2026), trouvé à l'installation de `dev` sur le PC : sous Windows,
    les icônes du menu étaient décalées d'un cran sous Réglages (Quit avec l'icône de
    téléchargement, `cannot put the icon of Quit (position 13)` dans le journal), car la
    table des positions gardait « Ouvrir le journal ». Le menu Windows est maintenant
    construit à partir de la même liste ordonnée que celle des positions
    (`windows_menu::FIXED`), avec un test qui la compare au menu du §6. 425 tests (Mac),
    404 (PC). Installé sur le PC : plus d'avertissement, icônes justes (roue, flèche,
    marche/arrêt) validées par l'utilisateur.

### Jalon E — Mode API Spotify
- ⏳ **E1.** Auth (§3) : PKCE, serveur de callback, `token.json` (0600 / DPAPI), refresh
  avec mutex, `invalid_grant`, expiration à 6 mois.
- ⏳ **E2.** Client API (§4) : cache d'état, table des erreurs, intégration aux règles de
  choix de la cible. Depuis G1 : couper le son (imité par le volume), lecture aléatoire,
  répétition (§4 *Couper le son, lecture aléatoire et répétition*), et l'état lu pour
  les coches et le curseur du menu ; liste des appareils et transfert (§4 *API Spotify :
  changement d'appareil*).
- ⏳ **E3.** Onglet « Mode API Spotify » des Réglages, avec l'avertissement du §1. Depuis
  G1 : la section « Lire sur » du menu (§6).

### Jalon G — Fonctions en plus (avant la v1)
Décision de l'utilisateur (03/12/2026) : trois fonctions qui étaient hors v1 (§1) entrent
dans la v1. Une session par tâche, **une à la fois**, sur la branche
`milestone-g-extras`, dans l'ordre G1, G2, G3 (G3 juste avant la release, car elle
dépend des versions publiées). Chaque tâche commence par la faisabilité par lecteur et
les choix de l'utilisateur, notés ici avant le code.
- ✅ **G1. Actions en plus** : mute, liker le morceau, lecture aléatoire, répétition,
  changement d'appareil Spotify. Pour chaque action : ce que permet chaque lecteur (app
  Spotify sur macOS et Windows, Sonos, API Spotify), raccourci, bulle, ligne du menu,
  Réglages. Ce qui ne passe que par l'API Spotify attend le jalon E. *Terminé quand*
  les actions retenues marchent sur le Mac avec l'app Spotify (et les Sonos si elles
  sont joignables), avec leurs textes en français et en anglais, et que ce qui reste
  (Windows, mode API) est décrit pour C et E.
  - ✅ Faisabilité (03/12/2026, Mac de l'utilisateur, Spotify 1.3.11, macOS 27.2 ;
    `spike/spotify_mac.py` et `spike/sonos.py`, nouvelles commandes `extras`,
    `shuffle`, `repeat`, `star`, `gmute`, `playmode`). États notés avant chaque essai et
    remis après. **Sonos injoignables** (recherche vide, adresses connues muettes) : leur
    colonne vient de la documentation UPnP, à vérifier.

    | Action | App Spotify (Mac) | Sonos | Windows (C) | API (E) |
    |---|---|---|---|---|
    | Couper le son | Imité (volume 0, ancien volume retenu) | `SetGroupMute`, à vérifier | `ISimpleAudioVolume::SetMute`, à vérifier | Imité (`volume_percent=0`) |
    | Lecture aléatoire | `shuffling` lu et écrit, ~100 ms ; 10/10 allers-retours, un raté au tout premier essai (OK renvoyé, relu inchangé à 0,3 s) | `SetPlayMode`, à vérifier ; refus probable en Spotify Connect (UPnP 712) | SMTC, à vérifier | `PUT /me/player/shuffle` |
    | Répétition | `repeating` lu et écrit, ~100–260 ms, **oui/non seulement** | `SetPlayMode` | SMTC | `PUT /me/player/repeat` |
    | Liker | **Impossible** : `starred` en lecture seule, sa lecture échoue (−10000), son écriture est refusée (−10006) | Impossible | Impossible | `PUT /me/library?uris=` et `GET /me/library/contains` (scopes `user-library-modify`, `user-library-read`) ; `PUT /me/tracks` retiré en février 2026 pour les apps en mode développement |
    | Changer d'appareil | Impossible | Sans objet | Impossible | `GET /me/player/devices`, `PUT /me/player` (appareils du compte seulement) |

    `Spotify.sdef` donne le même code (`pReE`) à `shuffling enabled` et `repeating
    enabled` : inutilisables.
  - Choix de l'utilisateur (03/12/2026), une question à la fois :
    - actions : **tout sauf le like** (hors v1, §11). Couper le son, lecture aléatoire
      et répétition en G1 sur le Mac ; changement d'appareil avec E (mode API seulement) ;
    - action impossible : **bulle d'erreur et ligne du menu grisée** (pas d'action
      cachée) ;
    - couper le son : **bascule** ; Volume ± (et le curseur) rétablit le son en partant
      de l'ancien volume ; sans ancien volume connu, 30 % (§4) ;
    - répétition : **oui/non partout**, pas de « répéter le titre » ;
    - raccourcis : **aucun par défaut** (§7) ;
    - bulle : **icône et texte court** (§5) ;
    - menu : un **curseur de volume** sous la ligne du lecteur (demande de
      l'utilisateur, fonction nouvelle), **« Son coupé » juste dessous** (le mute avec le
      volume), **« Lecture aléatoire » et « Répétition »** dans leur section (§6) ;
    - changement d'appareil : une **section « Lire sur »** comme « Sortie » dans le menu
      Son de macOS, mode API seulement, sans raccourci (§4, §6) ;
    - textes (page locale avec les captures) : **validés** ; seul changement demandé, un
      menu moins large : la ligne des mises à jour devient « Mises à jour… », puis, le
      menu restant trop large avec un titre long, **largeur fixe et titres coupés**
      (titre, artiste et lecteur dessinés par Tinydial ; pas « couper seulement » ni
      « masquer les raccourcis ») (§6).
  - Écrit (Mac ; app Spotify et Sonos) :
    - Sonos : `GetGroupMute` / `SetGroupMute`, `GetTransportSettings` / `SetPlayMode`
      (refus 712 → « Action non disponible sur cette source ») ; une écriture de volume
      relative lève la sourdine ; commandes `--sonos-cli mute`, `modes`, `shuffle`,
      `repeat` ;
    - app Spotify : `shuffling` et `repeating` en Apple Events (booléens), valeur écrite
      qui fait foi 2 s (§4) ; commandes `--spotify-cli shuffle|repeat [on|off]` ;
    - contrôleur : actions Couper le son, Lecture aléatoire, Répétition ; volume retenu
      par cible pour la sourdine de l'app ; curseur du menu par la machine de volume ;
      état lu au rafraîchissement ; bulles ;
    - menu macOS : curseur, ligne « Son coupé », section Lecture aléatoire / Répétition ;
      titre, artiste et lecteur dessinés par Tinydial, menu de largeur fixe ; ligne
      « Mises à jour… » ; Windows : les trois lignes à coche, sans curseur ;
    - Réglages → Raccourcis : trois lignes de plus (8 en tout, elles tiennent) ;
    - outils : `--dev-actions` (`mute`, `shuffle`, `repeat`, `slider:N`),
      `--tray-remote` (`view muted`, `mute`, `shuffle`, `repeat`, `track`, `player`),
      `--osd-remote` (`muted`, `shuffle`, `repeat`).
  - Essais (03/12/2026) : `cargo test` (340 tests), `cargo check` Windows passent.
    Chaîne complète avec l'app Spotify (`--dev-actions`, journal) : son coupé à 0 avec
    75 retenu, retour à 75 ; Volume + pendant la sourdine → 80 ; doubles appuis sur
    Lecture aléatoire et Répétition (valeur écrite, pas de relecture) ; curseur à 40 puis
    75 ; état final identique au départ. Captures des bulles, du menu et de l'onglet
    Raccourcis en français et en anglais. Sonos injoignables : non essayé sur appareil.
  - Gestes de l'utilisateur (04/12/2026, version de dev, app Spotify en pause), tous
    réussis et vérifiés dans le journal : raccourcis Couper le son (⌃⌥M) et Lecture
    aléatoire (⌃⌥S) définis dans Réglages → Raccourcis et affichés dans le menu ; curseur
    du menu (bulle qui suit, une écriture à la fin du glissement, 33 %) ; ⌃⌥M coupe le
    son (33 % retenus) et le rétablit, Volume + pendant la sourdine repart de 33 (→ 38) ;
    ⌃⌥S, 14 appuis jusqu'à 8 par seconde, alternent sans erreur ; Répétition par le menu,
    oui puis non. État final : aléatoire activé, répétition désactivée (comme avant) ;
    volume laissé à 38 % (choix de l'utilisateur). Rapport : `G1-REPORT.md`.
  - **Essais Sonos** (du 05 au 08/12/2026, Arc Ultra et One, branche `sonos-checks`,
    version de `dev` installée, puis celle de la branche ; rapport `SONOS-REPORT.md`) :
    - sourdine de groupe : `SetGroupMute` sur le coordinateur, relue juste ; un membre
      répond 701. Volume ± pendant la sourdine la lève (`SetGroupMute(0)` avant le
      snapshot), aussi au milieu d'une rafale. Groupe « Arc Ultra + One » : les deux
      enceintes suivent le volume du groupe ;
    - aléatoire et répétition sur une file Sonos : `SetPlayMode` d'une moitié du mode,
      bulles ~80 ms après la touche ; sur une radio (Sonos Radio) : **712**, bulle
      « Action non disponible sur cette source » ;
    - entrée TV : sourdine et volume marchent ; Lecture/Pause, aléatoire et répétition
      refusés sans envoi, bulle d'erreur ~50 ms après la touche ; menu : Précédent,
      Lecture, Suivant, Lecture aléatoire et Répétition grisés ;
    - menu pendant la lecture (une enceinte, puis le groupe) : titre, lecteur et
      volume, curseur, coches justes, tout actif ;
    - **Spotify Connect** : `SetPlayMode` accepté (pas de 712) et relayé à Spotify, mais
      relu `NORMAL` : la bascule activait toujours, coches vides. Corrigé selon le choix
      de l'utilisateur (§4) : par l'app quand elle pilote le groupe, sinon refus et lignes
      grisées (commit `a6fbcc2`, 3 tests de plus ; `--tray-remote` : `view connect`).
      Vérifié sur le groupe : l'aléatoire bascule par l'app (bulle 69–84 ms après la
      touche, coches justes) ; Spotify quitté, refus et lignes grisées. En lecture
      automatique (morceaux proposés après la fin d'un album), Spotify ignore
      l'aléatoire, quel que soit le chemin : l'app répond « ok » sans l'appliquer ;
    - défaut vu par l'utilisateur (07/12) : « Son coupé » cochée sous « Sonos
      injoignable ». Les coches sont maintenant remises en ordre à chaque
      rafraîchissement (§6, commit `adc8284`) ;
    - triangle et ligne « Erreur : » : nouvelle règle de l'utilisateur (07/12, §5,
      §6 *Icône*), commit `04961b0` ;
    - réponses de l'utilisateur (07/12) aux questions des essais : pas de grisé d'avance
      sur une radio ; Précédent sur une radio → « Action non disponible sur cette
      source » (commit `29411a5`, test avec un faux serveur à plusieurs réponses) ;
      libellé « SetPlayMode refused (UPnP 712) » dans le journal ; lecture automatique
      de Spotify : limite connue (§4, README, commit `a038044`) ;
    - **Précédent sur une radio**, essayé le 08/12 avec la version de `f38fd3a`, sur
      l'Arc Ultra (Sonos Radio), par la touche ⌃⌥⌘← : position au-delà de 3 s, donc
      `Seek`, qui répond 701. Bulle « Action non disponible sur cette source » 84 ms
      après la touche, vue par l'utilisateur. Journal : « Seek refused (UPnP 701) on a
      Stream source ». Le cas `Previous`, sous 3 s, n'est couvert que par le test ;
    - Sonos remises en état le 08/12, au choix de l'utilisateur : deux groupes séparés
      (leur état normal), Arc Ultra à 32 % et One à 12 %, mode `NORMAL`, sans sourdine.
- ✅ **G2. Touches média du clavier** (⏯, ⏭, ⏮, et peut-être les touches de volume) :
  faisabilité sur macOS (event tap et permission Accessibilité, ou autre voie) et
  Windows, choix de l'utilisateur (quelles touches, réglage activé ou non par défaut,
  ce que deviennent les touches de volume du Mac). *Terminé quand* les touches retenues
  pilotent le lecteur sur le Mac, avec la permission expliquée dans l'app et le README.
  - Fait (04-12/12/2026, rapport `G2-REPORT.md`) : les six touches (§4), tap de session
    actif sur `NX_SYSDEFINED` dans son propre fil, réglage désactivé par défaut (§7),
    ligne du menu (§6), README (*Features*, *Permissions*, *Uninstall*). Raccourcis
    macOS sans la règle Cmd ou Ctrl (§7). Windows : rien d'écrit, le travail pour C est
    décrit dans le rapport (§6 du rapport : `WH_KEYBOARD_LL`, sans permission).
  - Essais avec l'utilisateur (12/12/2026, Arc Ultra en lecture) : Volume ± pilotent
    l'Arc, bulle 0 à 40 ms après la touche (une relecture des lecteurs au plus, ~40 ms),
    volume écrit en 170 à 240 ms (dont ~150 ms de regroupement voulu des appuis) ; ⏯ sur
    la source télé : « Action non disponible sur cette source ». Permission donnée,
    retirée pendant l'interception puis réactivée : Tinydial suit en 0,52 à 0,54 s, sans
    redémarrage, **sans gel** (l'utilisateur tapait pendant le retrait).
  - Lecture de la permission : `AXIsProcessTrusted` garde sa réponse et ne redemande
    qu'à la notification de la liste, parfois avant que TCC ait le changement (il a
    gardé « accordée » après un retrait) ; `CGPreflightPostEventAccess` garde le refus du
    lancement. Tinydial demande donc à **WindowServer** : il crée un tap actif qui ne
    reçoit rien (masque 0) et le détruit aussitôt (0,05 ms), chaque seconde avec le tap,
    toutes les 5 s sans, et 0,5 s après chaque changement de la liste.
  - Bug corrigé pendant les essais : sans tap (permission manquante), le fil tournait à
    99 % d'un cœur (une run loop sans source rend la main tout de suite) ; il attend
    maintenant sur une variable de condition. 372 tests.
- ✅ **G3. Mises à jour automatiques** : vérification des versions publiées,
  téléchargement et installation (`tauri-plugin-updater` ou autre), signature des mises
  à jour, permissions macOS gardées ou non d'une version à l'autre (app signée ad hoc),
  réglage pour la désactiver, README (« nothing sent over the Internet »). *Terminé
  quand* une mise à jour d'une version à la suivante marche de bout en bout sur le Mac.
  - Faisabilité (12/12/2026, rapport `G3-REPORT.md`, page
    `design/review/out/g3-faisabilite.html`) : `tauri-plugin-updater` 2.14.1, TLS
    aws-lc-rs (§2), poids +1,5 Mo.
  - Choix de l'utilisateur (12/12/2026) : signature de l'app **auto-signée stable**
    (§8 *macOS*) ; vérification au lancement + 1 min puis toutes les 24 h, et par le
    menu ; télécharger puis proposer dans le menu ; réglage activé par défaut (§7) ;
    README : la vérification quotidienne remplace « nothing sent over the Internet » ;
    sur le Mac géré de l'utilisateur, **mises à jour actives** aussi (§8).
  - Clés (12/12/2026) : clé des mises à jour (minisign `9C0E07D063267D29`, sans mot de
    passe) et certificat « Tinydial Code Signing » (valable jusqu'au 07/12/2046) créés
    dans `~/.tauri/` sur le Mac de l'utilisateur, à sa demande, par Claude dans un
    panneau Rex, sans afficher les clés privées. Certificat dans le trousseau de session.
    Secrets GitHub posés le 13/12/2026 à la demande de l'utilisateur, lus dans
    `~/.tauri/` sans être affichés : `TAURI_SIGNING_PRIVATE_KEY`, `APPLE_CERTIFICATE`,
    `APPLE_CERTIFICATE_PASSWORD` (`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` absent : clé
    sans mot de passe). Premier run avec eux (`spotify-quit`) : Windows signé ; macOS
    « failed to resolve signing identity », le bundler ne retenant que les identités
    valides. Lui faire confiance sur la machine de la CI (`security add-trusted-cert`)
    n'a pas suffi (run 49146803134) : avec `APPLE_CERTIFICATE`, le bundler de Tauri ne
    retient que les certificats d'Apple (« Developer ID Application: »…). La CI importe
    donc elle-même le `.p12` dans un trousseau temporaire, et le bundler signe par le
    nom de l'identité (`APPLE_SIGNING_IDENTITY`), comme sur le Mac. Run 49147646486
    (13/12/2026) **vert** : `.app`, `.dmg` et `Tinydial.app.tar.gz` signés « Tinydial
    Code Signing » (`CSSMERR_TP_NOT_TRUSTED` pour `find-identity`, sans effet sur
    `codesign`) avec sa signature de mise à jour `.sig` ; installeur Windows et son
    `.sig`. Pas de release (pas de tag).
    Copie des clés hors du Mac faite le 12/12/2026 : iCloud Drive › `Tinydial-cles`
    (choix de l'utilisateur, copie en clair, identique à `~/.tauri/`).
  - Code : `updates.rs` (fil « updates » : planning en heure murale, relu toutes les
    10 min pour la veille ; vérification, téléchargement, installation, relance par
    `open` une fois le processus fini, pour l'instance unique), ligne du menu
    (`UpdatesLine`), bulle `OsdIcon::Update`, réglage `update_check`, CI. macOS
    seulement en G3 ; Windows en C6. 424 tests après la
    fusion de `dev` (D6 et C) ; `cargo check` Windows sans avertissement.
  - Essai de bout en bout (12/12/2026, Mac de l'utilisateur, macOS 27.2, géré par MDM) :
    builds 0.1.1 et 0.1.2 signés avec le certificat, `latest.json` servi en local
    (HTTP sur `127.0.0.1`) :
    - 0.1.1 installée par-dessus l'ancienne app ad hoc : Réseau local gardé (Sonos
      trouvés, aucune demande) ;
    - archive signée par une autre clé : **refusée**, à la vérification automatique
      (1 min après le lancement) comme depuis le menu (bulle « Mise à jour refusée :
      signature non valide », vue par l'utilisateur) ; rien d'installé ;
    - archive de la 0.1.2 annoncée comme 0.1.3 : **refusée** (`SignedVersionMismatch`),
      même bulle ;
    - bonne 0.1.2 : téléchargée et vérifiée (3,2 Mo, 14 ms en local), puis
      « Installer la version 0.1.2 et relancer » : installée en 56 ms, relancée en
      moins d'1 s, **une seule instance**, sans mot de passe ni demande du système ;
      même exigence de signature (certificat), Réseau local gardé, pas de quarantaine ;
      17 Mo de mémoire ;
    - poids : app 6,1 Mo, archive 3,1 Mo.
  - Pendant l'essai, la session D6 a relancé Tinydial sur le même Mac (l'utilisateur a
    cliqué dans le menu de D6, qui ouvrait GitHub) : l'essai a repris après D6.
  - Non vérifié : la signature par la CI (certificat non approuvé, importé dans un
    trousseau temporaire), au premier run ; un proxy système (non géré par le plugin).
  - Terminé le 12/12/2026 : build final de la branche (0.1.0, signé, endpoint GitHub)
    installé dans `/Applications` ; textes et README validés par l'utilisateur.

### Jalon F — Release
- ✅ **F0. Nom** (décision de l'utilisateur, 02/12/2026), avant F1 : choisir avec
  l'utilisateur un nom sans marque (ni Spotify ni Sonos), libre (GitHub, boutiques
  d'apps, marques déposées), puis renommer l'app : nom affiché, identifiant du bundle,
  binaire, textes, dossier de données (avec reprise de l'ancien), installeur, dépôt
  GitHub (avec l'accord de l'utilisateur). *Terminé quand* l'app construite porte le
  nouveau nom partout, que les anciennes données sont reprises et que les tests
  passent.
  - Choix du nom (02/12/2026) : l'utilisateur voulait d'abord un mot inventé (9 noms,
    dont Molume, Volette, Dialto), puis a demandé des noms **anglais seulement** (9 de
    plus : Playdial, Tinydial, Tunedial, Menudial, Hushdial, Loudkey, Spinkey ;
    écartés : Hotdial, déjà une app d'appels, et Soundial, trop proche de « SoundDial »,
    une app macOS de volume). Vérifiés : Homebrew, dépôts GitHub du même nom, App Store
    Mac et iOS (API de recherche d'Apple), Microsoft Store et marques (recherches web,
    **sans valeur juridique** : surtout les registres américains), domaines `.com` et
    `.app`. Choisi : **Tinydial** (rien trouvé à ce nom, hors 3 petits dépôts GitHub ;
    `tinydial.app` libre, `.com` pris), écrit « Tinydial » (choix de l'utilisateur ; je
    recommandais « Playdial » puis « TinyDial »).
  - Renommé le 03/12/2026 : `productName`, identifiant `io.github.pesauvage.tinydial`,
    crate et binaire `tinydial`, titre et textes visibles (`messages.rs`, français et
    anglais : seul le nom change, sauf le message de la bulle sur la permission
    Automatisation, reformulé, §5), infobulle du tray, `Info.plist` et
    `InfoPlist.strings`, webview, variables de dev `TINYDIAL_*`, `package.json`, artefact
    de la CI, `CLAUDE.md`. Dossier de données et journal : §7 et §8, avec la reprise de
    SCVC (7 tests de la reprise, 1 des journaux ; 316 tests verts) et le lancement au
    démarrage qui repart de zéro (§7, choix de l'utilisateur).
  - Dépôt GitHub renommé en `pesauvage/tinydial` (accord de l'utilisateur, 03/12/2026) ;
    GitHub redirige l'ancienne adresse. Remote et lien « Voir les mises à jour » à jour.
  - Vérifié à l'écran (build release, macOS 27.2, sur une copie des données de
    l'utilisateur dans un dossier personnel factice) : reprise du dossier (réglages
    gardés, journaux renommés, `launch_at_login` effacé) ; barre des menus, menu, bulle,
    Réglages (titre « Tinydial — Réglages »), Finder et Moniteur d'activité
    (« Tinydial », « Tinydial Graphics and Media », « Tinydial Networking »), en
    français et en anglais.
  - Nouvel identifiant : macOS redemande les permissions Automatisation et Réseau local,
    et peut-être le coupe-feu (à dire dans le README, F1).
  - Installé chez l'utilisateur le 03/12/2026 (`ditto` dans `/Applications`, accord de
    l'utilisateur) : ses données SCVC reprises au premier lancement ; `SCVC.app` mis à
    la Corbeille. Demande Automatisation vue et acceptée, volume de l'app Spotify au
    clavier (bulle, menu « Spotify · xx % ») : OK ; le lancement au démarrage s'est
    réactivé après la première action réussie. Réseau local : aucune demande vue, mais
    les envois SSDP passent ; les Sonos n'étaient pas joignables (le spike non plus),
    **test des Sonos avec Tinydial à refaire**. Clos le 03/12/2026 (validé par
    l'utilisateur).
- ✅ **F1. README** : installation, permissions macOS (Automatisation, Réseau local),
  Sonos, premier lancement macOS et Windows ; mode API : guide Spotify Developer, section
  Sécurité (modèle et révocation). Passage de SCVC à Tinydial (F0) : quitter et
  supprimer `SCVC.app`, permissions à redonner, données reprises.
  - Choix de l'utilisateur (03/12/2026) :
    - README **en anglais seul** (`README.md`) ; la règle de `CLAUDE.md` suit ;
    - licence **GPL-3.0-or-later**, « Copyright (C) 2026 pesauvage » ; `LICENSE` est le
      texte de gnu.org ;
    - Windows et mode API, pas encore prêts : **une ligne en haut** (« macOS only for
      now… »), rien d'autre. L'installation Windows (SmartScreen), le guide Spotify
      Developer et la section Sécurité viendront avec C et E3 ;
    - captures : 3 PNG en clair, en anglais, dans `docs/` (la bulle, le menu, les
      Réglages) ; à la relecture, seule la bulle est gardée ;
    - pas de Mac non géré pour l'instant : la procédure du dmg téléchargé est écrite
      d'après le §8 et vérifiée en F2.
    - à la relecture, **retirés du README** : le cas du Mac géré par MDM et le passage
      de SCVC à Tinydial (F0). La reprise des données de SCVC reste dans l'app (§7).
    - à la relecture aussi : pas de sommaire ; une section « Why » (l'histoire de
      l'utilisateur : Toastify sous Windows ne règle que le mélangeur de volume, aucune
      app légère multiplateforme pour piloter le volume de Spotify sur tout appareil) ;
      « Features » (5 points : raccourcis, appareil qui joue, choix automatique, bulle
      et icône, léger, gratuit et privé) ; sections « Use », `config.toml`, journal et
      Réglages retirées, avec les captures du menu et des Réglages : seule la capture
      de la bulle reste (`docs/bubble.png`).
  - Clos le 03/12/2026 (README relu et validé par l'utilisateur). Restent pour F2 : la
    procédure du dmg téléchargé sur un Mac non géré, et la page Releases, vide jusqu'à
    la release. Avec C et E3 : Windows, le guide Spotify Developer et la section
    Sécurité (rapport F1).
  - Contenu : pourquoi Tinydial, ses fonctions, configuration requise, installation et
    premier lancement (« Open Anyway », `xattr`), permissions (Automatisation, Réseau
    local, coupe-feu), Sonos
    (`sonos_hosts`), désinstallation, limites connues, compiler depuis les
    sources, licence. Chaque fait vérifié dans le
    code ou la spec (rapport F1).
- ✅ **F2. Release v1.0.0** (choix de l'utilisateur, 13/12/2026 : v1.0.0 sans le mode
  API ; le jalon E arrivera dans une version suivante, par les mises à jour
  automatiques). *Terminé quand* la release v1.0.0 est publiée sur GitHub avec le dmg,
  l'installeur, les archives de mise à jour, leurs `.sig` et `latest.json`, et que les
  Tinydial 0.1.0 installés sur le Mac et le PC (endpoint GitHub) la trouvent,
  l'installent et relancent.
  - Version 1.0.0 dans `Cargo.toml`, `Cargo.lock`, `tauri.conf.json`, `package.json`
    et `package-lock.json`.
  - Onglet « Mode API » des Réglages **gardé** tel quel (interrupteur grisé
    « Disponible dans une prochaine version ») : choix de l'utilisateur, 13/12/2026, ma
    recommandation.
  - README : liens vers la dernière release (`releases/latest`) avec le nom des
    fichiers, phrase du mode API (« will come in a later version ») et une limite
    connue « No Spotify API mode yet ». Pas de nouvelles conditions de Spotify à relire
    pour cette version (sans mode API).
  - CI de la branche (run 49154829835, 13/12/2026) : verte, installeur 1.0.0 et sa `.sig`
    (`version:1.0.0`), dmg 1.0.0, mais **sans `Tinydial.app.tar.gz`** ni sa `.sig` :
    les cibles du bundle (`dmg`, `nsis`) n'incluaient pas `app`, seule cible macOS qui
    produit l'archive de mise à jour (« no updater-enabled targets were built »). Le
    job `release` aurait échoué faute d'archive. Corrigé par `tauri.macos.conf.json`
    (cibles `app` et `dmg`, fusionné par Tauri sur macOS seulement).
  - Tag `v1.0.0` sur 0bcb2ab (run 49158244080) : builds verts, job `release` en échec
    (« No such file: dist/Tinydial.app.tar.gz.sig ») : l'artefact macOS garde ses
    dossiers (`dmg/`, `macos/`), que `latest.json` et `files: dist/*` ne voyaient pas.
    Aucune release créée. Corrigé : étape « Flatten the files » avant `latest.json`
    (essayée sur les fichiers du run 49157407906). Tag supprimé puis reposé sur le correctif
    (accord de l'utilisateur).
  - Brouillon (run 49165799784) vérifié : 6 fichiers (`latest.json`, dmg, installeur,
    `Tinydial.app.tar.gz`, deux `.sig`) ; `latest.json` en 1.0.0, URL
    `releases/download/v1.0.0/…` pour `darwin-aarch64` et `windows-x86_64`, signatures
    égales aux `.sig`, faites pour `version:1.0.0` par la clé `9C0E07D063267D29` ; app du
    dmg signée « Tinydial Code Signing » (`certificate leaf = H"db2d…2cf4"`),
    `codesign --verify --strict` OK.
  - **Publiée** le 14/12/2026 en release normale (choix de l'utilisateur, ma
    recommandation : `releases/latest` ne voit pas les pre-releases, les apps
    n'auraient pas trouvé la 1.0.0) : https://github.com/pesauvage/tinydial/releases/tag/v1.0.0.
    Notes de la v1.0.0 : présentation, téléchargements, « pas encore de mode API ». Les
    suivantes ne diront que les changements (nouveautés, corrections : choix de
    l'utilisateur).
  - **Mac de l'utilisateur** (Mac géré, 0.1.0 de G3 dans `/Applications`, 14/12/2026) :
    « Rechercher les mises à jour… » → 1.0.0 trouvée en 570 ms, téléchargée et vérifiée
    (3 218 832 octets, 520 ms) ; « Installer la version 1.0.0 et relancer » → installée
    en 53 ms, Tinydial 1.0.0 relancé 1,0 s plus tard, une seule instance ; nouvelle
    vérification : « 1.0.0 is the latest ». App : même exigence désignée (certificat),
    `codesign --verify --strict` OK, pas de quarantaine. **Automatisation gardée** :
    volume de l'app Spotify au clavier sans erreur. Touches média : activées ce jour-là
    pour la première fois dans les Réglages (désactivées avant la mise à jour), macOS a
    demandé la permission, accordée ; ⏯ et Volume ± ensuite reçus. Ce n'est donc pas un
    essai « permission gardée » (G2 l'a vérifié, essai 4).
  - **Restent à faire** :
    - **Réseau local après la mise à jour** : l'utilisateur n'était pas chez lui
      (« no speaker found »), Sonos non joignables ; vérifier chez lui que les Sonos
      sont trouvées sans demande de macOS (gardé de 0.1.1 à 0.1.2 en G3) ;
    - **PC** (0.1.0 de `spotify-quit`, endpoint GitHub) : éteint ; essai de la mise à jour
      vers la 1.0.0 à faire (le mécanisme a été vérifié en C6 avec un serveur local) ;
    - premier lancement du dmg téléchargé (« Open Anyway », `xattr`) sur un **Mac non
      géré** (aucun disponible ; le Mac de l'utilisateur est géré par MDM, §8), et
      l'avertissement SmartScreen d'un installeur téléchargé par un navigateur.
- 🔄 **Release v1.0.1** (accord de l'utilisateur, 27/12/2026) : C10 (touche seule
  comme raccourci sous Windows, crans rapides d'une molette) et C11 (plus de
  plantage à l'arrêt de Windows). *Terminé quand* la release v1.0.1 est publiée
  (release normale) avec les mêmes 6 fichiers que la v1.0.0, et que les Tinydial installés sur le Mac et le PC la trouvent, l'installent et
  relancent.
  - Version 1.0.1 dans `Cargo.toml`, `Cargo.lock`, `tauri.conf.json`, `package.json`
    et `package-lock.json` ; 431 tests sur le Mac. Branche `release-1.0.1`
    rebasée sur `dev` (f4e0958, avec C11) le 28/12/2026.
  - Notes en anglais, seulement les changements (choix de l'utilisateur en F2).

### Tests unitaires
Sur la logique pure :
- machine à états de la logique de volume (debounce et plafond) ;
- clamp ;
- table des réponses HTTP ;
- choix de la cible ;
- parsing des réponses SOAP, de la topologie des groupes et des métadonnées DIDL ;
- parsing et migration de la config ;
- calcul de l'échéance du token ;
- menu du tray : variantes de l'en-tête, choix de l'image d'icône selon le volume,
  cadence du polling, veille et réseau (D2) ;
- textes : chacun dans les deux langues, mêmes variables, règle de langue, messages de
  la bulle mesurés dans les deux langues (D5).

## 10. Risques

- **Politique Spotify** (mode API seulement) : les règles du mode développement changent
  régulièrement (5 utilisateurs, Premium du propriétaire, expiration à 6 mois). Le
  modèle « chacun son Client ID » isole au maximum l'app, mais un changement d'API peut
  exiger un correctif rapide. Le mode local n'en dépend pas.
  - Annonce du 08/12/2026 (Spotify for Developers) : le mode développement devient le
    niveau **Personal** (toujours 5 utilisateurs par app) ; l'« Extended Quota » devient
    le niveau **Business**, ouvert à toute entreprise vérifiée (KYB). Nouvelles
    conditions (Developer Terms et Policy), en vigueur pour les développeurs existants le
    **07/01/2027** : à relire avant E et F2. Depuis juillet 2026, le quota est compté par
    compte développeur (jusqu'à 25 Client ID), et un 429 de quota porte
    `"reason": "QUOTA_EXCEEDED"` (à distinguer du 429 de débit en E2). Rien ne change
    pour les endpoints du lecteur, PKCE, les scopes ni l'expiration à 6 mois (déjà au §3).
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
- **Clés de signature** (G3) : perdre la clé privée des mises à jour empêche d'en
  publier d'autres (il faudrait faire réinstaller l'app à la main) ; perdre ou changer
  le certificat auto-signé fait perdre les permissions macOS à tous. Les deux sont à
  sauvegarder hors du Mac. Une fuite de la clé des mises à jour permettrait de pousser
  une app piégée : elle ne vit que chez l'utilisateur et dans les secrets GitHub.
- **Build non signé** : les étapes Gatekeeper changent selon les versions de macOS. À
  revalider à chaque version majeure.

## 11. Pistes après la v1

Rien de cette section n'entre en v1 (décision de l'utilisateur, 28/11/2026).

- **Liker le morceau** (écarté de la v1 en G1, 03/12/2026) : seule l'API Spotify le
  permet (`PUT /me/library?uris=…`, `DELETE /me/library`, `GET /me/library/contains`,
  scopes `user-library-modify` et `user-library-read`). Il marcherait pour toute cible
  dont Tinydial connaît l'URI du morceau : l'app Spotify (`id of current track`) comme
  une Sonos en Spotify Connect (`<res>` de la DIDL). L'app Spotify du Mac ne le permet
  pas (`starred` en lecture seule et en panne).

- **Backend Google Cast** : piloter les enceintes et TV Google Cast (Google Home Mini,
  TV Sony BRAVIA…) sans l'app Spotify de l'ordinateur ni le mode API.
  - Découverte en mDNS (`_googlecast._tcp`, déjà observée au spike de l'étape 0).
  - Protocole Cast (TLS, port 8009) : savoir quelle app tourne (Spotify) et si elle
    joue, régler le volume de l'appareil, et probablement play/pause.
  - Cas couvert : lecture lancée depuis le téléphone vers une enceinte Cast, sans app
    Spotify sur l'ordinateur. Aujourd'hui, seul le mode API le couvre.
  - Non faisable sur le même principe : les enceintes Spotify Connect « natives »
    (protocole propriétaire, identifiants chiffrés) et le téléphone.
