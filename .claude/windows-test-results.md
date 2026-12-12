# Tinydial, jalon C : résultats des tests sur le PC Windows

À remplir par la session de test du PC (`.claude/windows-test-brief.md`), puis à
commiter : le chef de projet le lit sur le Mac. Pour chaque point : résultat (✅ / ❌ /
⚠️), mesure, capture (décrite, fichier dans `build-pc/`), correction et commit.

Essai du 05/12/2026, piloté depuis le Mac par SSH : Claude Code ne peut pas tourner
sur le PC. Les programmes sont lancés dans la session de bureau de l'utilisateur par
des tâches planifiées (`\Tinydial\TinydialJob1..3`, interactives, intégrité moyenne,
priorité normale). Les captures passent par `capture.ps1`, et les films par un
enregistreur d'images horodatées (BitBlt toutes les 8 ms, environ 125 images/s), à
la place de ffmpeg. Le détail est dans `C-PC-REPORT.md` (non commité).

## Machine
- Windows (édition, version, build) : Windows 11 Pro, 10.0.26300, 64 bits.
  **Affichage en anglais (en-US)**. Langues : en-US (clavier US) puis fr-FR (clavier
  « French (Standard, AZERTY) », A000040C).
- Écrans (définition, mise à l'échelle) : deux écrans de 24 pouces, 1920 × 1080 à
  100 %. Le principal est à gauche, le second à droite (x = 1920). Carte AMD Radeon
  RX 7900 XTX, 144 Hz.
- Barre des tâches (position, masquage) : en bas, centrée, non masquée, 48 px. Mode
  Windows sombre, mode des applications sombre, transparence activée. Accent
  #8D6F08 (doré).
- Cartes réseau (`ipconfig`) : Wi-Fi seul actif (192.168.1.22/24, profil privé).
  Ethernet et Bluetooth sont déconnectés. Deux « Local Area Connection* 9/10 »
  (Wi-Fi Direct) ont une adresse link-local (169.254.x).
- Spotify (version, installation classique ou Microsoft Store) : 1.3.11.2657,
  installation classique (`%APPDATA%\Spotify`), lancé au démarrage.
- Sonos (enceintes, groupes) : Arc Ultra (192.168.1.79) et One (192.168.1.200), en
  deux groupes séparés au moment de l'essai.
- Autres apps à raccourcis globaux lancées au démarrage : Toastify (notifications
  Spotify), Logitech G HUB, Discord, Steam.

## Passage de SCVC à Tinydial
- SCVC sur ce PC (installé, `%APPDATA%\SCVC`, `Run\SCVC`) : ✅ **jamais installé ni
  lancé**. On ne trouve ni `%APPDATA%\SCVC`, ni `%LOCALAPPDATA%\SCVC`, ni valeur
  `Run\SCVC`, ni entrée de désinstallation SCVC ou Tinydial, ni `%APPDATA%\Tinydial`.
  L'étape 2 du brief est sans objet.
- Reprise au premier lancement (ligne du journal, `config.toml`, journaux) : non
  testable ici. Le premier lancement a écrit un `config.toml` neuf (`no config file,
  writing the defaults`).
- Désinstallation de SCVC ensuite (`%LOCALAPPDATA%\SCVC`, `Run\SCVC`,
  `%APPDATA%\Tinydial` intact) : sans objet.

## Build et tests
- `cargo build` : ✅ en 76 s (premier build, debug), sans avertissement. Outils :
  rustc 1.100.1 (stable-msvc), Build Tools de VS 2022 (MSVC 14.44, SDK 10.0.26100),
  WebView2 158.
- `cargo test` (nombre, échecs) : ✅ 333 tests, 0 échec (compris
  `osd::windows::tests::messages_fit_the_bubble`).

## C1 : bulle et raccourcis
- Création, polices trouvées : ✅ `osd: fonts Segoe UI Variable Text and Segoe Fluent
  Icons`, puis `osd: layered window created`. Toutes les bulles de `--osd-demo`
  s'affichent (en anglais).
- Place et taille (100 / 125 / 150 %), écran du curseur : ✅ à 100 % : 280 × 48 px,
  centrée (x = 820..1100), le bas 12 px au-dessus de la zone de travail. La bulle
  Titre fait 280 × 60 px. Elle suit le curseur sur le second écran (`shown at
  (2716, 956)`) ✅. 125 et 150 % (12/12) : ✅ `scale 1.25` puis `scale 1.5` ;
  bulle d'environ 350 × 60 puis 420 × 72 px, centrée, le bas 15 puis 18 px au-dessus
  de la zone de travail, texte et icône nets (`scale125.png`, `scale150.png`).
- Rendu clair, sombre, accent, contraste élevé : ✅ fond sombre 44/44/44 à 97 %,
  fond clair 249 à 96 % (mesurés sur noir et sur blanc). Filets justes (sombre :
  35 % noir dehors, 7 % blanc dedans ; clair : 6 % noir). Barre dans les nuances
  claire et foncée de l'accent doré. Icônes justes (0 à 3 ondes, lecture, pause,
  suivant, précédent, triangle orange). Changement d'accent et contraste élevé :
  à faire.
- Non activante, clic traversant, au-dessus du plein écran : ✅ (08/12, bulle tenue
  par `--osd-remote`, réaffichée toutes les 0,8 s) : la frappe continue dans le
  Bloc-notes sans perte de lettre ; un clic sur la bulle place le curseur du
  Bloc-notes dessous ; la bulle reste visible par-dessus une vidéo du navigateur en
  plein écran.
- Accent et mode Windows en direct : ✅ accent passé en manuel (bleu-vert, rouge,
  vert #00CC6A) : la barre prend la nuance claire de chaque accent en une seconde
  (vert : capture `accent-green.png`). Mode Windows clair : bulle claire, barre dorée
  foncée, menu du tray en clair (`tray: Windows mode light`) (`mode-light.png`).
  Réglages remis (accent automatique, mode sombre, accent sur la barre des tâches).
  La première capture après le changement montrait encore l'ancien doré : sans
  doute prise pendant que l'utilisateur changeait de couleur.
- Animations (entrée, sortie, barre, défilement mesuré) : ✅ mesurées sur des films
  (125 images/s). Entrée : opaque en 0,12 s, montée de 4 px en 70 ms (le rebond ne
  se voit pas à 100 %). Sortie : fondu de 0,23 s ; la bulle Volume reste 1,2 s.
  Défilement : pause de 0,96 s, 113,5 px en 3,2 s (35 px/s), pause de 0,9 s.
  `--osd-ramp` : barre de 0 à 100 % en 0,73 s, sans à-coup. Images : intervalle
  médian de 14,2 ms, mais 18 % des intervalles sautent un tick (28 à 35 ms) :
  fluidité du défilement à juger à l'œil.
- « Effets d'animation » désactivés : ✅ (08/12) le code prend le mode réduit (plan de
  2,4 s) ; le titre long ne défile pas : il s'efface en fondu puis réapparaît sur sa
  fin (vu par l'utilisateur). Réglage remis sur On.
- Acrylique (`dwm-layered`, `dwm-plain`, `accent`) et conclusion : ⚠️ seul `accent`
  floute (coins arrondis, grain). `dwm-plain` et `dwm-layered` donnent un gris uni
  (#454545 à #474747) : c'est le repli de Windows pour une fenêtre inactive, et la
  bulle ne s'active jamais. Clic traversant, mode clair et transparence désactivée
  sur `accent` : à faire.
- Raccourcis enregistrés : ✅ `5 of 5 shortcuts registered`, avec Toastify, G HUB,
  Discord et Steam lancés.
- Gestes (08/12, Spotify jouant sur le PC) : ✅ Lecture/Pause (« Playing », 0 ms après
  la touche, règle 5 puis 2) ; Volume + (bulle 50 % tout de suite, barre dorée,
  écriture 165 ms après : debounce) ; Suivant (« Next » à 1 ms, puis le titre à
  417 ms : délai de SMTC) ; Précédent après 10 à 16 s : « Start of track » ; juste
  après : « Previous », puis le titre à 412 ms. Bulle nette (vu par l'utilisateur).
- Répétition (délai, cadence, modificateur relâché, répétition de l'OS) :
  - ❌ puis corrigé : réglages de Windows (500 ms, 33,3 ms) mais un pas toutes les
    46 à 47 ms (minuteur arrondi au tick de 15,6 ms), soit ~21/s : **trop rapide
    pour l'utilisateur**. Décision : jamais plus vite que la cadence par défaut du
    Mac (83 ms), sur les deux systèmes, répétitions calées sur l'heure prévue
    (commit 7b4960e, 2 tests). Mesuré ensuite : 507 à 514 ms puis 84 ms en moyenne
    (76 à 95 ms). « C'est mieux, ça me va. »
  - ✅ Maj relâchée seule : `repeat stopped, a modifier was released`, la barre
    s'arrête aussitôt. Pas de `repeated press ignored` (`MOD_NOREPEAT` tient).
  - ❌ **Avec une app administrateur au premier plan** (ATK HUB, intégrité haute) :
    un seul pas. UIPI cache l'état du clavier à Tinydial (intégrité moyenne) :
    `GetAsyncKeyState` donne 0 pour toutes les touches (sonde dans le même contexte
    que Tinydial), le plugin envoie `Released` aussitôt. Le raccourci lui-même passe.
    Décision : laisser Windows répéter le raccourci, sans `MOD_NOREPEAT`.
    ✅ Corrigé (commit ef6e5b6, `global-hotkey` 0.8.0 recopié dans
    `src-tauri/vendor/`) : les répétitions de Windows ne passent que si la touche
    ne paraît plus tenue ; Tinydial reconnaît l'état caché (modificateurs lus
    relâchés à l'appui) et suit ces répétitions, le volume au plus toutes les
    83 ms, les autres actions une seule fois par appui. Mesuré avec ATK HUB au
    premier plan : premier pas, 509 ms, puis un pas toutes les 94 ms (Windows
    répète toutes les 31 ms, un sur trois passe), arrêt au relâchement (vu par
    l'utilisateur). Suivant tenu 2 s : un seul morceau ✅. Bureau au premier plan :
    répétition de Tinydial inchangée (500 ms puis ~80 ms).

## C2 : app Spotify locale
- Session SMTC (id), Spotify ouvert sans lecture : ✅ id `Spotify.exe`. ⚠️ Spotify
  ouvert (au démarrage, ou rouvert) sans avoir rien joué a une session SMTC mais
  pas de session audio : l'état et le volume échouent avec « Spotify isn't
  responding ». Ici, c'est le cas à chaque ouverture de session (Spotify démarre
  avec Windows). Question pour le chef de projet.
- État, titre, position : ✅ après une lecture, justes ; la position avance.
- Précédent (avant et après 3 s) : ✅ après 3 s, retour au début du titre ; avant
  3 s, titre précédent. Suivant et lecture/pause marchent.
- Volume du mélangeur (relecture, N − 1 ?, latences) : ✅ +5, −5, +20 et −20 relus
  justes, sans N − 1, en 6 ms environ. L'utilisateur a vu bouger le curseur du
  mélangeur de Windows, pas celui de Spotify.
- Spotify Connect (état, commandes, volume) : ✅ l'app du PC jouant sur le groupe
  Sonos : SMTC décrit la lecture distante (titre, état, position) ; lecture/pause,
  suivant et précédent passent. Le volume du mélangeur n'agit pas sur les Sonos
  (45 → 50, le groupe reste à 13 %) ; la règle de cible choisit le groupe Sonos.
- Spotify fermé : ✅ `running` false, « Spotify isn't open », rien n'est envoyé,
  Spotify n'est pas relancé.
- Pas de session audio : ⚠️ voir la première ligne (Spotify ouvert sans lecture).

## C3 : Sonos
- Découverte (durée) : ✅ les 2 enceintes à 525 et 681 ms, fin à 739 ms, topologie
  en 435 ms environ.
- Pare-feu (invite ou non) : aucune règle pour `tinydial.exe`, `NotifyOnListen` à
  True ; la découverte marche sans règle ; aucune invite signalée par l'utilisateur
  pendant les essais. README : invite possible, autoriser les réseaux privés.
- Plusieurs cartes réseau : ✅ les deux cartes Wi-Fi Direct en link-local ne gênent
  pas.
- Wi-Fi coupé puis rallumé : non refait à part (le PC est passé en Ethernet) ; le réveil
  du 08/12 (réseau revenu, Sonos retrouvées seules 7 s après) couvre le cas.
- Commandes sur le groupe : ✅ groupe « Arc Ultra + One » à 13 % (Arc 14, One 12) :
  volume ±5 en 32 à 42 ms, pause et lecture en 60 ms environ, suivant en 48 ms,
  précédent en 71 ms. Volumes remis à 13, 14 et 12.

## Tray : menu et icône (parties Windows de D2)
- Icône (netteté, tailles, 0 / 10 / 50 / 100 %, sans volume, triangle, bascule de mode) :
  à 80 % et 16 px : noire sur la barre claire, blanche sur la barre sombre dorée,
  nette, bascule en direct au changement de mode ✅ (`tray-light3.png`,
  `tray-dark.png`). Windows l'a d'abord rangée dans le menu caché ; le réglage
  « Other system tray icons » ne l'en a pas sortie, l'utilisateur l'a glissée sur la
  barre.
  ❌ puis corrigé : au changement d'échelle, l'icône gardait la taille de l'échelle
  précédente (125 % : 16 px au lieu de 20 ; 150 % : 20 px étirés en 24, un peu flous).
  Le message de Windows arrive avant que la barre des tâches change d'échelle. Le tray
  relit l'échelle 0,7 s et 2,5 s après (commit 4c6cfb6) : 150 % → 24 px au lancement,
  100 % → 16 px, 125 % → 20 px ✅.
  États simulés (`--tray-remote`, 12/12, sombre, 32 × 32 capturés) : volume 0, 3, 45,
  100 et sans volume justes ; erreur avec bulles actives : pas de triangle ; erreur
  avec bulles coupées : triangle orange ; bulles rallumées : icône normale ✅.
- Menu (lignes, icônes, raccourcis, mode sombre, variantes, clics) : ✅ (08/12 et
  12/12). Mode sombre, une icône Fluent nette par ligne, raccourcis alignés à droite,
  lignes d'information en gris (titre japonais bien affiché, « Spotify · 75% »).
  Clic gauche et clic droit ouvrent le même menu, 5 ms après sa mise à jour
  (`opens after its refresh (5 ms)`). Un clic sur Pause / Play agit comme le
  raccourci, avec sa bulle. Raccourci Suivant menu ouvert : un seul Suivant, le menu
  se ferme (normal sous Windows). Open Log ouvre le journal dans le Bloc-notes ;
  Check for Updates ouvre la page Releases dans le navigateur ✅.
  Variantes (`menu-noplayer.png`, `menu-unreachable.png`, `menu-tv.png`,
  `menu-error.png`) : « No player found » et « Can't reach Sonos » en tête, commandes
  grisées ; TV : « Arc Ultra + One (Sonos) · 45% », commandes grisées ; erreur :
  « Error: Can't reach Sonos », le morceau, l'enceinte, commandes actives ✅.
  ⚠️ Mineur : l'info-bulle « Tinydial » de l'icône s'affiche par-dessus le menu ouvert.
- Gestes de D2 (1 à 5) :

## Réglages (parties Windows de D3)
- Mise en page (volet, clair et sombre, barre de titre), captures :
- Hauteur (lignes `settings window: …`, mise à l'échelle) :
- Couleur d'accent (et changement) :
- Lecteurs (Spotify lancée / fermée, Sonos coupé puis rallumé) :
- Saisie (Ctrl+Alt, Win+Alt, Win+lettre, Alt seul, conflit, ✕, valeurs par défaut) :
- AZERTY (nom affiché, touche qui déclenche, signes, deux dispositions) :
- Copier-coller :
- Lancement au démarrage (build `target`, version installée : clé, interrupteur,
  Gestionnaire des tâches, reconnexion) :

## Veille, verrouillage, réseau
- Type de veille (`powercfg /a`) :
- Veille et réveil : ✅ vécus pendant la pause (05/12 → 08/12) : `system: Lock` et
  `system: Sleep` à 23:59:46 ; à 01:59:49 un `NetworkChanged` seul (passage en veille
  prolongée : veille après 1 h, veille prolongée après 2 h) ; au réveil le 08/12 :
  « Can't reach Sonos » tant que le Wi-Fi manque (`os error 10051`/`10065`), trois
  `tray icon: cannot change it … (os error 1460)` (barre des tâches pas prête),
  `sonos: answering again after 7 s`, ligne d'erreur retirée, icône remise,
  `system: Unlock`. ⚠️ `system: Wake` **deux fois** (à 200 ms d'écart), contre le §6
  (« n'en garde qu'un ») : deux découvertes, sans gêne. Mémoire après 3 jours
  (debug) : 6,8 Mo privés.
- Verrouillage (et changement d'utilisateur) :
- Wi-Fi coupé puis rallumé :

## C4 : installeur et icônes
- `npx tauri build` : ✅ (12/12, après `npm install` dans le dossier du projet, accord
  de l'utilisateur) 142 s ; `Tinydial_0.1.0_x64-setup.exe` de **1,7 Mo** ; Tauri
  télécharge NSIS 3.13 au premier build.
- Installation : installeur copié dans Téléchargements avec la marque « téléchargé »
  (`Zone.Identifier`, ZoneId=3). Avertissement « éditeur inconnu », passé en un clic
  (texte exact non relevé). Pas d'invite administrateur ✅. Installé dans
  `%LOCALAPPDATA%\Tinydial` (`tinydial.exe` 4,8 Mo, `uninstall.exe`) ✅. Installeur en
  anglais (Windows en anglais). WebView2 déjà présent. ❌ puis corrigé : éditeur
  « github » dans Applications (déduit de l'identifiant) → `publisher` « pesauvage »
  (commit 0e23513, pas réinstallé pour le voir).
- Premier lancement : la version installée reprend `%APPDATA%\Tinydial` ✅.
  Lancement au démarrage : grisé dans une copie `cargo build` (voulu), actif dans la
  version installée : `Run\Tinydial` = `"…\AppData\Local\Tinydial\tinydial.exe"` ✅.
- Mémoire (jeu de travail privé, colonne du Gestionnaire des tâches) : Réglages ouverts :
  `tinydial.exe` 7,6 Mo + 6 processus WebView2 ≈ 103 Mo ; 2 min après leur fermeture :
  WebView2 arrêté, `tinydial.exe` **8 Mo** ✅ (Mac : 14 Mo).
- Mise à jour par-dessus, Tinydial ouvert : « Tinydial is running! Click OK to kill
  it », puis relancé ; config identique (empreinte), entrée de démarrage gardée ✅.
- Désinstallation (Settings → Apps) : app, `Run\Tinydial`, entrée de désinstallation,
  `%APPDATA%\Tinydial`, données WebView2 et raccourci du menu Démarrer supprimés ✅.
  Config de développement remise ensuite (copie faite avant C4).

## Langue
- Liste des langues de Windows, ligne `language: …` du journal : ✅ en-US puis
  fr-FR ; `language: en (system: en-US)`.
- Textes en français (menu, bulle, erreurs, Réglages) : non faits. Windows est
  affiché en anglais, et l'utilisateur a choisi de ne pas en changer.
- Essai en anglais (fait ou non, édition de Windows) : langue lue, menu, bulle, Réglages,
  installeur ; langue remise en français :

## Bulle du système et écran (demande du chef de projet, D6, 08/12)
Deux écrans (principal à gauche). Volume + puis Volume − simulés (`keybd_event`,
volume général inchangé, 30), captures du bas des deux écrans (`fly-c1..3-*.png`) :
- souris et fenêtre active (Discord) à droite : bulle de Windows **à gauche** ;
- souris à gauche, fenêtre active à droite : **à gauche** ;
- fenêtre active à gauche, souris à droite : **à gauche**.
Windows 11 affiche sa bulle de volume **toujours sur l'écran principal**, quels que
soient la souris et la fenêtre active. Tinydial, lui, suit l'écran de la souris
(`shown at (2716, 956)` sur le second écran).

## Corrections (commits)
- f07c6ea : partie Windows du README (validée par l'utilisateur).
- 9d0c696 : aléatoire grisé pour Spotify sous Windows ; répétition écrite gardée 2 s.
- 0e23513 : éditeur de l'installeur.
- ef6e5b6 : répétition du volume avec une app administrateur au premier plan (UIPI).
- 4c6cfb6 : le tray relit l'échelle de la barre des tâches après un changement d'affichage.
- 7b4960e : répétition du volume plafonnée à la cadence du Mac, calée sur l'heure
  prévue.

## Fusion de dev (G1, 12/12) et essais
- Fusion de `dev` (1c5711c) : commit c018fc7 ; G1 porté sous Windows (99fd0e1) :
  lignes à coche du menu natif (Mute, Shuffle, Repeat, sans icône, avec leur
  raccourci), « Check for Updates… », icônes de bulle Mute (E74F), Shuffle (E8B1),
  Repeat (E8EE), aléatoire et répétition de Spotify par SMTC. Pas de curseur de volume
  dans le menu natif (rien pour l'instant, §6). 372 tests verts sur le PC.
- Volume Sonos depuis le PC (Sonos réactivées) : Arc Ultra (télé) 15 → 20 → 15 %,
  écriture 156 à 170 ms après la touche ✅ (la question de l'utilisateur).
- Menu réel, Arc Ultra sur la télé (`menu-g1-tv.png`) : Mute actif ; Previous, Play,
  Next, Shuffle et Repeat grisés ✅. Mute par le menu : sourdine en 28 ms, bulle
  « Muted », en-tête « · muted », Mute coché (`menu-g1-muted.png`) ; second clic : son
  et bulle 15 % ✅.
- Spotify du PC par SMTC : la répétition se lit et s'écrit ; la valeur relue change
  100 à 300 ms après l'écriture (valeur écrite gardée 2 s, comme sur Mac).
  L'aléatoire : la session dit l'offrir, mais le lit toujours éteint (bouton vert dans
  Spotify) et ignore l'écriture ❌. Décision : « Lecture aléatoire » grisée quand la
  cible est le Spotify du PC (commit 9d0c696, testé en unitaire ; pas vu en vrai, la
  télé gardait la cible). L'API Spotify pourra le faire.
- Icône, nouvelle règle du triangle (`--tray-remote`, 32 × 32) : aucun lecteur, bulle
  activée ou coupée : triangle ; Sonos injoignable : triangle ; lecteur pilotable,
  bulle activée ou coupée : pas de triangle ; action ratée bulle coupée : triangle ;
  bulle activée : pas de triangle ; son coupé : image 0 % ✅. L'icône de Windows
  n'est pas fixe : elle suit `icon_choice` depuis D2.
- Coches : Mute, Shuffle et Repeat cochés, alignés sur les icônes
  (`menu-g1-checks.png`) ✅. Sous Windows, les coches sont remises à l'état connu à
  chaque mise à jour et après chaque clic (la ligne cochée par Windows au clic attend
  la réponse du lecteur) ; `drift` reste un outil macOS.
- ❌ (commun aux deux systèmes) : l'Arc Ultra sur l'entrée TV se dit `PLAYING` même
  télé en pause, puis éteinte : la règle 1 la garde comme cible, et le Spotify de
  l'ordinateur en lecture ne l'est jamais.

## Décisions de l'utilisateur
- Langue : essai en anglais seulement sur ce PC (Windows y est en anglais), pas
  d'essai en français.
- 12/12 : « Lecture aléatoire » grisée pour le Spotify du PC (SMTC ne la gère pas).
- 12/12 : un groupe sur l'entrée TV ou ligne ne compte « en lecture » que si rien
  d'autre ne joue : le Spotify de l'ordinateur en lecture passe devant (à porter dans
  la règle 1 du §1, commun aux deux systèmes ; non codé ici). Seul un Spotify qui
  sort par l'ordinateur est concerné : en Spotify Connect, la Sonos qui le joue a
  Spotify pour source et reste « en lecture » (règle 1 inchangée).
- 12/12 : ordre du volet des Réglages voulu : Général, Shortcuts, Players, API Mode
  (commun aux deux systèmes, §7 ; pour le chef de projet, non codé ici).
- 12/12 : essais allégés. Non testés, risque jugé faible : contraste élevé,
  variantes de l'essai acrylique (clic traversant, mode clair, transparence
  coupée), verrouillage seul (Win+L ; veille et réveil vus), mesures fines de
  hauteur et de mise en page des Réglages. Gardés : Réglages en version courte,
  installeur, Sonos.

## Changements de spec proposés
- §1 *Cible des commandes*, règle 1 : exclure l'entrée TV et l'entrée ligne tant que
  l'app Spotify locale joue (décision du 12/12 ci-dessus).
- §4 *Couper le son, lecture aléatoire et répétition*, Windows : répétition par SMTC
  (relue en retard, valeur écrite gardée 2 s) ; aléatoire impossible par SMTC, ligne
  grisée, possible par l'API.
- §6 : pas de curseur de volume dans le menu natif de Windows pour l'instant.

## Gênes pour l'usage quotidien (pour C5)
