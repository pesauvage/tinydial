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
  (2716, 956)`) ✅. 125 et 150 % : à faire.
- Rendu clair, sombre, accent, contraste élevé : ✅ fond sombre 44/44/44 à 97 %,
  fond clair 249 à 96 % (mesurés sur noir et sur blanc). Filets justes (sombre :
  35 % noir dehors, 7 % blanc dedans ; clair : 6 % noir). Barre dans les nuances
  claire et foncée de l'accent doré. Icônes justes (0 à 3 ondes, lecture, pause,
  suivant, précédent, triangle orange). Changement d'accent et contraste élevé :
  à faire.
- Non activante, clic traversant, au-dessus du plein écran :
- Animations (entrée, sortie, barre, défilement mesuré) : ✅ mesurées sur des films
  (125 images/s). Entrée : opaque en 0,12 s, montée de 4 px en 70 ms (le rebond ne
  se voit pas à 100 %). Sortie : fondu de 0,23 s ; la bulle Volume reste 1,2 s.
  Défilement : pause de 0,96 s, 113,5 px en 3,2 s (35 px/s), pause de 0,9 s.
  `--osd-ramp` : barre de 0 à 100 % en 0,73 s, sans à-coup. Images : intervalle
  médian de 14,2 ms, mais 18 % des intervalles sautent un tick (28 à 35 ms) :
  fluidité du défilement à juger à l'œil.
- « Effets d'animation » désactivés :
- Acrylique (`dwm-layered`, `dwm-plain`, `accent`) et conclusion : ⚠️ seul `accent`
  floute (coins arrondis, grain). `dwm-plain` et `dwm-layered` donnent un gris uni
  (#454545 à #474747) : c'est le repli de Windows pour une fenêtre inactive, et la
  bulle ne s'active jamais. Clic traversant, mode clair et transparence désactivée
  sur `accent` : à faire.
- Raccourcis enregistrés : ✅ `5 of 5 shortcuts registered`, avec Toastify, G HUB,
  Discord et Steam lancés. Gestes : à faire.
- Répétition (délai, cadence, modificateur relâché, répétition de l'OS) : délai
  500 ms et intervalle 33,3 ms lus dans Windows (`--osd-ramp`). Touche maintenue :
  à faire.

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
  True ; la découverte marche sans règle. Invite vue ou non : à demander.
- Plusieurs cartes réseau : ✅ les deux cartes Wi-Fi Direct en link-local ne gênent
  pas.
- Wi-Fi coupé puis rallumé : à faire.
- Commandes sur le groupe : ✅ groupe « Arc Ultra + One » à 13 % (Arc 14, One 12) :
  volume ±5 en 32 à 42 ms, pause et lecture en 60 ms environ, suivant en 48 ms,
  précédent en 71 ms. Volumes remis à 13, 14 et 12.

## Tray : menu et icône (parties Windows de D2)
- Icône (netteté, tailles, 0 / 10 / 50 / 100 %, sans volume, triangle, bascule de mode) :
- Menu (lignes, icônes, raccourcis, mode sombre, variantes, clics) :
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
- Veille et réveil :
- Verrouillage (et changement d'utilisateur) :
- Wi-Fi coupé puis rallumé :

## C4 : installeur et icônes
- `npx tauri build` :
- Installation (SmartScreen, emplacement, langue, WebView2) :
- Premier lancement (dossier, config, journal) :
- Mémoire (repos, Réglages ouverts, après fermeture) :
- Mise à jour par-dessus :
- Désinstallation :

## Langue
- Liste des langues de Windows, ligne `language: …` du journal : ✅ en-US puis
  fr-FR ; `language: en (system: en-US)`.
- Textes en français (menu, bulle, erreurs, Réglages) : non faits. Windows est
  affiché en anglais, et l'utilisateur a choisi de ne pas en changer.
- Essai en anglais (fait ou non, édition de Windows) : langue lue, menu, bulle, Réglages,
  installeur ; langue remise en français :

## Corrections (commits)

## Décisions de l'utilisateur
- Langue : essai en anglais seulement sur ce PC (Windows y est en anglais), pas
  d'essai en français.

## Changements de spec proposés

## Gênes pour l'usage quotidien (pour C5)
