# Tinydial, jalon C sur le PC Windows : brief de la session de test

## Pour l'utilisateur, avant de lancer la session
1. Installer les outils (section « Outils » ci-dessous, une seule fois).
2. Récupérer la branche, dans un terminal PowerShell :
   ```powershell
   cd $HOME\Documents
   git clone https://github.com/pesauvage/tinydial.git   # la première fois
   cd tinydial     # ou cd SCVC, si le dépôt a été cloné sous son ancien nom
   git remote set-url origin https://github.com/pesauvage/tinydial.git
   git fetch origin
   git switch milestone-c-windows
   git pull
   ```
3. Quitter SCVC ou Tinydial s'il tourne déjà (icône de la zone de notification →
   Quitter). Si SCVC (l'ancien nom de l'app) a été installé sur ce PC, **ne le
   désinstallez pas encore** : la session vous dira quand, pour garder ses réglages.
4. Lancer Claude Code dans ce dossier avec ce brief :
   ```powershell
   claude "Lis .claude/windows-test-brief.md et suis-le."
   ```

---

Tu es la session de test du **jalon C (Windows à parité)** de Tinydial, sur le PC Windows
de l'utilisateur. Tu travailles seule : pas de chef de projet joignable, pas de Rex.
L'utilisateur est devant toi.

## Ce qui t'attend
Le code Windows a été **écrit sur un Mac, compilé pour Windows (et lié avec
`cargo-xwin`), testé par la CI sur `windows-latest`, mais jamais lancé sur un PC**.
Attends-toi à des plantages ou à des rendus faux : ton travail est de tester, de
mesurer, de corriger sur place, et de consigner chaque résultat.

La branche contient aussi D2 (menu du tray vivant, icône qui montre le volume), fait
et testé sur le Mac, et ses parties Windows écrites après coup sur le Mac : menu avec
icônes Segoe Fluent, icône du volume, veille, verrouillage et réseau. Elle contient
enfin D3 (fenêtre Réglages), fait sur le Mac, et ses parties Windows branchées après
coup sur le Mac : couleur d'accent, état de Spotify, noms des touches selon la
disposition du clavier, lancement au démarrage. Tout se teste ici en une fois (décision
de l'utilisateur).

L'app s'appelait **SCVC** jusqu'à la tâche F0 ; elle s'appelle maintenant **Tinydial**
(binaire `tinydial.exe`, dossier de données `%APPDATA%\Tinydial`, installeur
`Tinydial_0.1.0_x64-setup.exe`, dépôt `github.com/pesauvage/tinydial`). Le dossier
local du dépôt et les branches gardent l'ancien nom : ne les renomme pas. Si SCVC a
déjà tourné sur ce PC, commence par le passage de SCVC à Tinydial (plus bas), avant
tout lancement de l'app.

À lire d'abord :
- `CLAUDE.md` (règles du projet ; ce qui concerne Rex et le Mac ne s'applique pas ici) ;
- `SPEC.md` : §1 (nom, cible des commandes, *Langues*), §2 (pièges Tauri, `auto-launch`),
  §4 (volume, app Spotify locale, Sonos), §5 (bulle, partie Windows, et *Quand l'OSD
  est désactivé*), **§6 en entier** (menu, variantes, icône, rafraîchissement), **§7 en
  entier** (Réglages, raccourcis, lancement au démarrage, dossier de données et
  reprise de celui de SCVC), §8
  (Windows), §9 jalon C, D2, D3 et D5 ;
- le code Windows : `src-tauri/src/osd/windows.rs` (bulle), `osd/layout.rs`
  (métriques `WINDOWS`), `osd/shadow.rs`, `osd/acrylic_spike.rs`,
  `spotify_win/` (SMTC et mélangeur), `shortcuts/repeat.rs` (répétition),
  `tray/mod.rs` (modèle du menu, commun), `tray/windows.rs` (menu et icône),
  `tray/windows_menu.rs`, `tray/windows_icon.rs`, `system/windows.rs` et
  `system/windows_messages.rs` (veille, verrouillage, réseau), `win_theme.rs`,
  `sonos/ssdp.rs`, `messages.rs` (tous les textes visibles, en français et en anglais),
  `settings/mod.rs` et `settings/platform.rs` (fenêtre Réglages), `src/settings.js`,
  `src/settings.css`, `shortcuts/label.rs` (noms des touches, disposition du clavier),
  `shortcuts/mod.rs`, `autostart.rs`,
  `src-tauri/windows/hooks.nsh`, `src-tauri/tauri.conf.json`,
  `.github/workflows/build.yml`.

## Règles
- **Français** avec l'utilisateur ; code, commentaires et messages de commit en anglais,
  à l'impératif, comme l'historique.
- **Un geste à la fois** : quand il faut l'utilisateur, demande-lui une seule action, en
  langage simple (« Appuyez sur Ctrl + Alt + Maj + flèche haut et gardez-la enfoncée deux
  secondes »), dis-lui ce qu'il doit regarder, attends sa réponse, puis passe au suivant.
- **Vrais appareils** : avant chaque test, note le volume de l'app Spotify (mélangeur de
  Windows) et des Sonos ; rétablis-les après.
- **Ne lance jamais Spotify** toi-même. S'il est fermé et qu'un test en a besoin,
  demande à l'utilisateur de l'ouvrir.
- Ne pas installer d'autre logiciel que ceux de la section « Outils » sans l'accord de
  l'utilisateur.
- **Corrige sur place** ce qui ne marche pas, avec un test unitaire quand la logique s'y
  prête. Commits au fil de l'eau, en anglais, fichiers ajoutés **un par un**
  (`git add <fichier>`). Interdits : `git add -A`, `git add .`, `git commit -a`,
  `git merge`, pousser autre chose que `milestone-c-windows`, **commiter `SPEC.md`**.
  Tu ne modifies pas `SPEC.md` : propose les changements dans les résultats.
- **Pousser** la branche `milestone-c-windows` seulement avec l'accord explicite de
  l'utilisateur, à chaque fois. Jamais `dev`.
- Ne journalise jamais de jeton ni de code.
- Une décision produit qui n'est pas dans la spec (un comportement, un texte, un
  réglage) : pose la question à l'utilisateur avec ta recommandation, et note-la dans
  les résultats pour le chef de projet.
- **Textes** : tout texte visible (menu, bulle, message) va dans la table de
  `messages.rs`, en français et en anglais, jamais en dur dans le code Windows. Un
  nouveau texte ou une traduction : propose-les à l'utilisateur et fais-les valider.
- **Instance unique** : avant `cargo run`, vérifie qu'aucun `tinydial.exe` ne tourne
  (`tasklist /FI "IMAGENAME eq tinydial.exe"`) ; sinon la seconde instance ne fait
  qu'ouvrir les Réglages de la première. Ni aucun `scvc.exe` (l'ancien nom), tant que
  le passage de SCVC à Tinydial n'est pas fait.

## Résultats
- `C-PC-REPORT.md` à la racine (ignoré par git) : ton journal détaillé, au fil de l'eau.
- `.claude/windows-test-results.md` (commité, pour le chef de projet qui le lira sur le
  Mac) : le modèle est déjà là ; remplis chaque point (résultat, mesure, capture
  décrite, correction et commit). Ajoute en fin de fichier les changements de spec que
  tu proposes et les décisions de l'utilisateur.
- Captures et films : dans un dossier `build-pc/` à la racine (ignoré par git, comme
  tous les `build-*`). Décris-les dans les résultats.
- À la fin, commite `.claude/windows-test-results.md`, demande l'accord de pousser,
  et termine `C-PC-REPORT.md` par la ligne `C PC PRÊT`.

## Outils (une seule fois, avec l'accord de l'utilisateur)
Dans un PowerShell :
```powershell
winget install --id Git.Git -e
winget install --id Rustlang.Rustup -e
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
winget install --id OpenJS.NodeJS.LTS -e
winget install --id Gyan.FFmpeg -e          # films de la bulle (facultatif)
```
- Puis, dans un nouveau terminal : `rustup default stable-msvc` et `rustc -V`.
- WebView2 : déjà présent sous Windows 11 ; sous Windows 10, vérifier dans « Applications
  installées » (« Microsoft Edge WebView2 Runtime »), sinon
  `winget install --id Microsoft.EdgeWebView2Runtime -e`.
- Le shell de Claude Code sous Windows est Git Bash. Les commandes PowerShell passent
  par `powershell -NoProfile -Command "…"` ou `-File`.
- Le réseau local n'est pas bloqué comme dans le bac à sable du Mac. Si la découverte
  Sonos échoue tout de suite avec une erreur réseau, demande à l'utilisateur de lancer
  la même commande dans son propre terminal et de te coller la sortie.

## Commandes utiles
Toutes depuis `src-tauri/`, en build de debug (en release, l'app n'a pas de console :
les outils n'affichent rien).
- `cargo build && cargo test` : doivent rester verts (les tests Windows tournent ici :
  `osd::windows::tests::messages_fit_the_bubble` mesure les messages avec la police de
  la bulle).
- `RUST_LOG=tinydial=debug cargo run` : l'app ; le journal est aussi dans
  `%APPDATA%\Tinydial\logs\tinydial.log`.
- Bulle : `cargo run -- --osd-demo` (toutes les bulles), `--osd-ramp` (Volume +
  maintenue), `--osd-preview` (balayage largeur puis vitesse), `--osd-preview 340 50`,
  `--osd-acrylic-spike` (essai d'acrylique, 15 s).
- Bulle pilotée par fichier, pour les captures : `cargo run -- --osd-remote
  ../build-pc/remote.txt`, puis écrire des commandes dans ce fichier (une par ligne, il
  est vidé à la lecture) : `hold on`, `volume 45`, `volume 45 Arc Ultra + One (Sonos)`,
  `player on`, `pause`, `play`, `start`, `next`, `previous`, `track TITRE | ARTISTE`,
  `title TITRE`, `error TEXTE` ou `error CLÉ` (un texte de la table, dans la langue de
  Tinydial : `error SonosUnreachable`), `width 340`, `speed 50`, `light`, `dark`, `system`,
  `backdrop white|black|none`, `hide`. Liste complète dans `src-tauri/src/dev.rs`.
  On peut aussi forcer le thème avec `TINYDIAL_OSD_THEME=light` ou `dark`.
- Capture d'écran (inclut les fenêtres en couches) :
  `powershell -NoProfile -ExecutionPolicy Bypass -File ../.claude/windows/capture.ps1 -Out ../build-pc/bulle.png -Bubble`
  (bas de l'écran du curseur, 900 × 360 px), ou sans `-Bubble` pour l'écran entier.
  Regarde ensuite l'image avec ton outil de lecture.
- Film : `ffmpeg -f gdigrab -framerate 60 -offset_x X -offset_y Y -video_size 900x360 -i desktop -t 8 ../build-pc/film.mp4`
  pendant `--osd-ramp` ou un titre long ; puis `ffmpeg -i film.mp4 -vf "crop=…,format=gray" …`
  pour mesurer image par image (position du texte, largeur de la barre).
- Tray piloté par fichier : `cargo run -- --tray-remote ../build-pc/tray.txt`, puis
  des commandes (une par ligne) : `view playing|paused|searching|noplayer|unreachable|tv|error`,
  `volume N` ou `volume none`, `error TEXTE` ou `error none`, `osd on|off` (le triangle
  ne s'affiche qu'avec une erreur et l'OSD désactivé), `locate` (écrit `icon X Y L H`,
  en pixels physiques, dans `../build-pc/tray.out`). Les états du contrôleur sont alors
  ignorés. `open` n'existe que sur le Mac : ici, c'est l'utilisateur qui ouvre le menu.
- Spotify sans Tauri : `cargo run -- --spotify-cli running state vol +5 vol -5 playpause wait 1500 playpause next wait 2500 prev`
  (`id` n'a pas de sens sous Windows).
- Sonos sans Tauri : `cargo run -- --sonos-cli discover state vol +5 vol -5`.
- Chaîne complète sans clavier : `RUST_LOG=tinydial=debug cargo run -- --dev-actions "vol+ vol- playpause playpause next prev"`
  (`vol+*N` : touche maintenue, `wait:MS` : pause).
- Réglages : menu → « Réglages… », ou lancer `tinydial.exe` une seconde fois (l'instance
  en cours ouvre ses Réglages). `RUST_LOG=tinydial::settings=debug` donne la taille de la
  fenêtre. Pour les captures : `TINYDIAL_SETTINGS_THEME=light|dark` (la fenêtre seule) et
  `TINYDIAL_SETTINGS_TAB=players|api|shortcuts|general` (premier onglet). `--settings-remote`
  n'existe que sur le Mac.
- Installeur : depuis la racine, `npm ci` puis `npx tauri build` →
  `src-tauri/target/release/bundle/nsis/Tinydial_0.1.0_x64-setup.exe`.

## Déroulé proposé
1. **Outils et build** : `cargo build`, `cargo test`. Corrige d'abord ce qui casse.
   Ces deux commandes ne lancent pas l'app : elles ne touchent pas au dossier de SCVC.
2. **Passage de SCVC à Tinydial**, avant le premier lancement de l'app (même
   `--osd-demo`), si SCVC a été installé ou lancé sur ce PC.
3. **Bulle seule** (C1, sans l'utilisateur) : `--osd-demo`, `--osd-remote` avec
   captures en clair et en sombre (`light` / `dark`), sur fond blanc et noir
   (`backdrop`), largeurs 260 / 280 / 400, titre long ; films de `--osd-ramp` et d'un
   titre qui défile ; `--osd-acrylic-spike`.
4. **Spotify** (C2) : `--spotify-cli`, puis les cas inconnus avec l'utilisateur.
5. **Sonos** (C3) : `--sonos-cli`, puis l'app complète au premier lancement.
6. **Raccourcis et chaîne complète** (C1) avec l'utilisateur : `cargo run`, gestes un par
   un.
7. **Tray** (menu, icône du volume ; parties Windows de D2) : `--tray-remote` et
   captures seul, puis le menu ouvert par l'utilisateur, puis les gestes de D2.
8. **Réglages** (parties Windows de D3) : captures seul, puis la saisie des raccourcis
   et le copier-coller avec l'utilisateur.
9. **Veille, verrouillage, réseau** avec l'utilisateur.
10. **Installeur** (C4) : build, installation, lancement au démarrage, mémoire (WebView2
   compris), désinstallation.
11. **Langue** : le français se vérifie tout du long ; l'essai en anglais vient tout à la
   fin, seulement si l'utilisateur l'accepte.

## Les points inconnus, et ce qu'il faut noter

### Passage de SCVC à Tinydial (si SCVC a tourné sur ce PC)
Pour Windows, Tinydial est une **autre app** que SCVC : autre dossier d'installation,
autre entrée de désinstallation. Au lancement, Tinydial **reprend** le dossier de
données de SCVC (§7 *Dossier de données*) : si `%APPDATA%\SCVC` existe et que
`%APPDATA%\Tinydial` n'existe pas, il le renomme, et `scvc.log*` devient
`tinydial.log*`. Le lancement au démarrage repart de zéro (choix de F0). Or le
désinstalleur de SCVC **efface** `%APPDATA%\SCVC` (et la valeur `Run\SCVC`) : l'ordre
compte, et SCVC doit être quitté (un dossier ouvert ne se renomme pas).
1. Repérer SCVC : Paramètres → Applications (SCVC installé ?), `%LOCALAPPDATA%\SCVC`,
   `%APPDATA%\SCVC` (noter son contenu et les réglages de `config.toml`),
   `reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v SCVC`. Rien de
   tout cela : passer, et le noter.
2. Vérifier que `%APPDATA%\Tinydial` n'existe pas (sinon la reprise ne se fera pas :
   le dire à l'utilisateur et décider avec lui) et que SCVC est quitté
   (`tasklist /FI "IMAGENAME eq scvc.exe"` ; sinon lui demander de le quitter par son
   icône).
3. **Lancer Tinydial une première fois** (`RUST_LOG=tinydial=debug cargo run`, ou la
   version installée si C4 est fait) : le journal dit `data folder of SCVC taken over
   from …; its launch_at_login (…) starts over undecided`. Vérifier :
   `%APPDATA%\SCVC` n'existe plus, `%APPDATA%\Tinydial` a l'ancien `config.toml`
   (mêmes raccourcis et réglages, sans `launch_at_login`) et `logs\tinydial.log`, les
   anciens journaux renommés (`tinydial.log.1`…). Un échec du renommage (ligne `cannot
   take over the data folder of SCVC`) : Tinydial part d'un dossier neuf ; le noter.
4. **Ensuite seulement**, l'utilisateur désinstalle SCVC (Paramètres → Applications →
   SCVC → Désinstaller). Vérifier : `%LOCALAPPDATA%\SCVC` et `Run\SCVC` ont disparu,
   `%APPDATA%\Tinydial` est intact.

### C1 : bulle et raccourcis
- **Création** : le journal dit `osd: layered window created` et `osd: fonts … and …`
  (Segoe UI Variable Text et Segoe Fluent Icons sous Windows 11 ; Segoe UI et Segoe MDL2
  Assets sous Windows 10). Noter les polices trouvées.
- **Place** : en bas au centre de l'écran du curseur, 12 px (à 100 %) au-dessus de la
  barre des tâches. Mesurer sur une capture l'écart réel et la taille (280 × 48 px à
  100 % ; × 1,25 ou × 1,5 selon la mise à l'échelle). Avec deux écrans (si possible),
  la bulle suit le curseur. Barre des tâches masquée automatiquement : juste au-dessus du
  bord de l'écran.
- **Rendu** : coins de 8 px, fond presque opaque (clair 249/249/249 à 96 %, sombre
  44/44/44 à 97 %), filet de 1 px, ombre vers le bas ; texte net (pas flou à 125/150 %) ;
  icônes : haut-parleur à 0/1/2/3 ondes, lecture, pause, suivant, précédent, alerte
  orange ; pourcentage « 45 % » aligné à droite ; barre à la couleur d'accent de
  Windows. Comparer à la maquette W-1 (§5 et `design/review/iter3.html`, section 5).
- **Thème** : suit « Choisir votre mode Windows » (barre des tâches), en direct au
  prochain affichage ; accent de Windows relu à chaque affichage (demander à
  l'utilisateur de changer de couleur d'accent) ; contraste élevé (thème de contraste) :
  couleurs du système, fond opaque, sans ombre.
- **Non activante et clic traversant** (geste) : pendant qu'une bulle est affichée,
  l'utilisateur tape dans le Bloc-notes (la frappe continue) puis clique sur la bulle
  (le clic atteint la fenêtre dessous).
- **Au-dessus de tout** : par-dessus une vidéo en plein écran du navigateur (F11). Un
  jeu en plein écran exclusif n'est pas garanti (§5).
- **Animations** : entrée en 0,2 s (fondu et montée de 4 px avec rebond, là où le Mac
  descend : choix à faire valider), sortie en fondu de 0,25 s, barre qui suit une touche
  maintenue sans à-coups, défilement à 35 px/s (pause 1 s, fin calée, pause 1 s, fondus
  de 12 px), titre long relevé pour tenir en 5 s, bulle 7 s au plus. Le minuteur vise
  ~64 images/s (tick de Windows de 15,6 ms) : mesurer sur film la régularité et la
  vitesse ; si c'est saccadé, envisager un fil d'animation calé sur `DwmFlush`.
- **« Effets d'animation » désactivés** (Paramètres → Accessibilité → Effets visuels) :
  fondu de 0,15 s sans mouvement, pas de défilement (début, puis fin en fondu), barre
  sans animation.
- **Acrylique** (`--osd-acrylic-spike`, choix de l'utilisateur : essayer le vrai) : pour
  chacune des trois fenêtres (`dwm-layered`, `dwm-plain`, `accent`), noter : flou visible
  ou non, coins, clair et sombre, « Effets de transparence » désactivés, et si un clic
  dessus atteint la fenêtre dessous. Conclure : une voie garde-t-elle le flou **et** le
  clic traversant ? Si oui, proposer (sans l'écrire en entier) comment la bulle
  l'adopterait ; sinon, la bulle garde son fond presque opaque.
- **Raccourcis** (§7) : par défaut `Ctrl+Alt+Shift+Up/Down/Space/Right/Left`. Le journal
  doit dire `5 of 5 shortcuts registered` ; noter tout refus et l'app qui tient déjà la
  combinaison.
- **Répétition** (geste) : Ctrl + Alt + Maj + flèche haut maintenue : un premier pas,
  puis après le délai du clavier (0,5 s par défaut) une répétition à la cadence du
  clavier (~30/s par défaut sous Windows, contre ~12/s sur le Mac : le volume monte vite).
  Noter si la cadence convient à l'utilisateur (sinon, question produit pour le chef de
  projet : plafonner la cadence ?). Relâcher Maj seul arrête la répétition (journal :
  `repeat stopped, a modifier was released`). Windows ne doit pas répéter lui-même
  (`MOD_NOREPEAT`) : chercher `repeated press ignored` dans le journal.

### C2 : app Spotify locale (SMTC et mélangeur)
- **Session** : `--spotify-cli running` ; le journal debug donne
  `spotify app: media session "…"` (id de l'app : `Spotify.exe`, ou celui du Microsoft
  Store). Noter l'id et la version de Spotify.
- **Spotify ouvert sans avoir rien joué depuis son lancement** : y a-t-il une session ?
  (sinon Tinydial le voit comme fermé).
- **État** : `state` donne-t-il lecture/pause, titre, artiste et **position** (la
  timeline de SMTC) ? La position avance-t-elle bien pendant la lecture ?
- **Précédent** : après plus de 3 s de lecture, revient-il au début du morceau ? Avant
  3 s, passe-t-il au morceau précédent ? (Tinydial prédit « Début du morceau » d'après la
  position : vérifier que la bulle dit juste.)
- **Volume** : c'est le volume de Spotify dans le mélangeur de Windows, distinct du
  curseur de Spotify. `vol +5` puis `vol -5` : relu juste (pas de défaut N − 1 comme sur
  le Mac) ? Le curseur du mélangeur bouge-t-il ? Le curseur interne de Spotify ne doit
  pas bouger. Mesurer les latences.
- **Spotify Connect** (l'app du PC joue sur une Sonos ou une enceinte Cast) : la session
  SMTC décrit-elle l'appareil distant (titre, état) ? Lecture/pause, suivant, précédent
  passent-ils ? Le volume du mélangeur a-t-il un effet sur l'appareil distant
  (probablement aucun) ? Noter précisément : c'est une décision à prendre pour le chef de
  projet (message, ou autre cible). Avec une Sonos, la règle 1 du §1 choisit de toute
  façon la Sonos quand elle joue.
- **Spotify fermé** (fermé par l'utilisateur) : `running` dit `false`, l'app affiche
  « Spotify n'est pas lancé » si elle le visait, et ne relance jamais Spotify.
- **Pas de session audio** dans le mélangeur (rien joué sur ce PC) : l'erreur actuelle
  est « Spotify ne répond pas » (détail dans le journal). Noter si le cas se produit ; un
  message dédié serait une décision produit.

### C3 : Sonos sous Windows
- **Découverte** : `--sonos-cli discover` : enceintes trouvées, en combien de ms.
- **Pare-feu** (décision : aucune règle) : au premier lancement de l'app (debug, puis
  installée), une invite du pare-feu Windows apparaît-elle ? Si oui : texte exact, choix
  fait, effet sur la découverte. Sans invite, les Sonos doivent être trouvées quand même
  (Windows laisse entrer 3 s les réponses à une recherche multicast).
- **Plusieurs cartes réseau** (`ipconfig` : Hyper-V, WSL, VPN…) : la recherche part-elle
  sur la bonne ? Sinon, noter les cartes ; repli possible : `sonos_hosts` dans
  `%APPDATA%\Tinydial\config.toml`.
- **Wi-Fi coupé puis rallumé** (geste, comme au B4e) : « Sonos injoignable », puis les
  Sonos reviennent seules (voir aussi « Veille, verrouillage, réseau »).
- Volume, lecture/pause, suivant, précédent sur le groupe, depuis l'app Sonos et en
  Spotify Connect, comme au B3/B4.

### C4 : installeur et icônes
- **Build** : `npx tauri build` passe ; taille de l'installeur.
- **Installation** (gestes) : avertissement SmartScreen (texte exact, « Informations
  complémentaires » → « Exécuter quand même ») ; pas d'invite administrateur ; installé
  dans `%LOCALAPPDATA%\Tinydial` ; installeur en français (Windows en français) ; WebView2
  déjà là ou installé par le bootstrapper (silencieux) ; icône de l'app (molette) dans le
  menu Démarrer.
- **Premier lancement** : `%APPDATA%\Tinydial\config.toml` avec les raccourcis Windows,
  `logs\tinydial.log`, et l'icône de la zone de notification (détails plus bas).
- **Mémoire** (§2, à comparer aux 14 / 56 / 31 Mo du Mac) : colonne « Mémoire » du
  Gestionnaire des tâches (jeu de travail privé) pour `tinydial.exe` et ses processus
  `msedgewebview2.exe`, au repos sans Réglages ouverts, Réglages ouverts, puis 2 min
  après leur fermeture. En PowerShell :
  `Get-Process tinydial, msedgewebview2 | Select Name, Id, @{n='MB';e={[int]($_.PrivateMemorySize64/1MB)}}`.
- **Mise à jour** : installer une seconde fois par-dessus : la config est gardée.
- **Désinstallation** (Paramètres → Applications) : l'app, l'entrée de démarrage
  (`HKCU\…\Run\Tinydial`, si elle existe) et le dossier `%APPDATA%\Tinydial` disparaissent
  (décision de l'utilisateur : toujours supprimer, sauf lors d'une mise à jour).

### Tray : menu et icône (parties Windows de D2)
Windows 11 range souvent une nouvelle icône dans le menu caché (flèche ^) : demander à
l'utilisateur de l'épingler (Paramètres → Personnalisation → Barre des tâches → Autres
icônes de la barre d'état système → Tinydial).
- **Icône seule** (`--tray-remote`, `locate`, puis une capture de la zone écrite dans
  `tray.out` avec une marge, agrandie) : `volume 0`, `volume 3` (montre 10 %),
  `volume 45` (50 %), `volume 100`, `volume none` (la molette fixe), `error Sonos
  injoignable` puis `osd off` (triangle orange à la place de la molette, l'arc garde
  le volume), `osd on` (plus de triangle). Noter : netteté à la mise à l'échelle du PC
  (journal : `tray: menu installed, N px icons (D dpi), … mode` ; l'icône prend 16 px
  à 100 %, 24 px à 150 %), glyphe noir sur barre claire et blanc sur barre sombre,
  bascule en direct quand l'utilisateur change de mode Windows (journal `tray: Windows
  mode …`).
- **Menu** (geste : l'utilisateur l'ouvre, clic gauche puis clic droit ; capture
  pendant qu'il est ouvert, par exemple `sleep 5` puis `capture.ps1` sur l'écran
  entier) :
  - les lignes du §6 : titre « Titre – Artiste », « Lecteur · N % », séparateur,
    Précédent, Lecture ou Pause, Suivant, séparateur, Réglages…, Ouvrir le journal,
    « Tinydial 0.1.0 — Voir les mises à jour », Quitter ;
  - une icône Segoe Fluent sur chaque ligne (note de musique, haut-parleur, précédent,
    lecture ou pause, suivant, engrenage, document, téléchargement, marche/arrêt), nette
    et à la taille du texte ; grises sur les lignes grisées ; les points de code sont
    dans `tray/windows_menu.rs` : si une icône manque ou n'est pas la bonne, la
    corriger là ;
  - le raccourci à droite : « Ctrl+Alt+Maj+← », « Ctrl+Alt+Maj+Espace »,
    « Ctrl+Alt+Maj+→ » (choix de l'utilisateur), aligné en colonne, écrit comme dans
    les Réglages (mêmes noms de touches, même lettre selon la disposition) ;
  - le menu sombre en mode Windows sombre, clair en mode clair, et ses icônes de la
    bonne couleur. Ce mode est forcé par une fonction non documentée de Windows
    (`win_theme::set_menus_dark`) : si le menu reste clair, le noter, et vérifier que
    la fenêtre Réglages n'en est pas changée (barre de titre) ;
  - variantes avec `--tray-remote` : `view noplayer` (« Aucun lecteur trouvé », trois
    commandes grisées), `view unreachable`, `view tv` (pas de titre, commandes grisées),
    `view error` (« Erreur : Sonos injoignable » en haut, triangle orange) ;
  - un clic sur Précédent, Lecture/Pause, Suivant fait comme le raccourci (bulle
    comprise) ; « Voir les mises à jour » ouvre la page Releases dans le navigateur ;
    « Ouvrir le journal » ouvre le fichier ; « Quitter » quitte.
- **Les gestes de D2** (testés sur le Mac sauf ce qui demande les Sonos), sous
  Windows, avec les vrais lecteurs :
  1. Lecture sur le groupe Sonos (depuis l'app Sonos ou en Spotify Connect) : ouvrir
     le menu → titre et artiste, « Arc Ultra + One (Sonos) · N % », « Pause » ;
     l'icône montre N arrondi.
  2. Changer le volume depuis l'app Sonos ou les boutons de l'enceinte, sans toucher
     Tinydial : l'icône et le menu suivent en 15 s au plus (lecture) ou à l'ouverture du
     menu.
  3. Entrée TV de l'Arc : menu sans titre, les trois commandes grisées, volume juste.
  4. Menu ouvert, appuyer sur Ctrl + Alt + Maj + → : une seule action « Suivant » (pas
     deux). Noter aussi si le raccourci marche pendant que le menu est ouvert.
  5. Ouvrir le menu pendant la lecture sur le groupe : il s'ouvre à jour, sans changer
     sous les yeux (journal : `tray menu: opens after its refresh (N ms)`, à noter).
  Les gestes de veille, de verrouillage et de réseau sont dans la section suivante ; la
  ligne « Réseau local » de macOS n'existe pas sous Windows.

### Réglages (parties Windows de D3)
- **Mise en page** (captures des quatre onglets, clair et sombre) : « Tinydial — Réglages »,
  volet de navigation à gauche (Lecteurs, Mode API, Raccourcis, Général), comme les
  Paramètres de Windows 11, et fenêtre centrée. La page suit le **mode des
  applications** (pas le mode Windows, que suivent la bulle et le menu) ; la barre de
  titre (dessinée par Tauri) doit avoir la même couleur que la page. Comparer à la
  variante Windows de D3 (`design/`, captures du rapport de D3 si elles sont là).
- **Hauteur** : celle du plus haut onglet, fixe ; changer d'onglet ne la change pas.
  Avec `RUST_LOG=tinydial::settings=debug`, le journal doit montrer **une seule** ligne
  `settings window: 760 × N pt` à l'ouverture. Deux lignes : la page a corrigé un écart
  (normal sur le Mac, pas attendu sous Windows) ; noter N, l'écart et la mise à
  l'échelle. Vérifier qu'aucun contenu n'est coupé ni suivi d'un vide, à 100 / 125 /
  150 %.
- **Couleur d'accent** : interrupteurs, curseurs et champ actif à la couleur d'accent
  de Windows (la nuance foncée en clair, la claire en sombre, comme la bulle). Geste :
  l'utilisateur change de couleur d'accent (Paramètres → Personnalisation → Couleurs),
  puis rouvre les Réglages : la nouvelle couleur. Sans accent lisible, le bleu de
  Windows 11 (#005FB8 / #60CDFF).
- **Lecteurs** : Spotify « Lancée » ou « Fermée » selon le processus `Spotify.exe`
  (ouvert sans rien jouer compte comme lancé ; rouvrir les Réglages après avoir ouvert
  ou fermé Spotify). **Pas de ligne Automatisation** sous Windows (décision du chef de
  projet). Sonos : la liste des enceintes ; l'interrupteur coupé puis rallumé sans
  redémarrer (la liste revient).
- **Saisie des raccourcis** (gestes, un à la fois, onglet Raccourcis, champ de
  « Volume + ») ; pendant la saisie, le journal dit `shortcuts suspended for a capture`,
  puis les raccourcis sont réenregistrés :
  1. Ctrl + Alt + une lettre : accepté, le champ l'écrit (« Ctrl + Alt + A »), le
     raccourci marche aussitôt, et le menu l'écrit (« Ctrl+Alt+A »).
  2. Win + Alt + une lettre : accepté ou « Refusé par Windows… » ; noter lequel.
     L'ordre affiché est « Win + Ctrl + Alt + Maj + … » (choix de l'utilisateur, C).
  3. Win + une lettre (Win + E par exemple) : souvent pris par Windows. Soit Windows
     fait son action et la saisie s'annule, soit le message « Refusé par Windows : déjà
     pris par une autre app ou par le système. » apparaît et l'ancien raccourci
     revient. Noter.
  4. Alt seul + une lettre : accepté (sous Windows, Ctrl, Alt ou Win suffit) ; noter si
     Alt ouvre autre chose dans la fenêtre.
  5. Le raccourci d'une autre action : « Déjà utilisé par « … » » ; puis ✕ (efface) et
     « Valeurs par défaut » (Ctrl+Alt+Maj+flèches et Espace).
- **Clavier AZERTY** (sans doute celui du PC) : saisir Ctrl + Alt + la touche marquée
  A. Le champ écrit « A », le menu « Ctrl+Alt+A », et **le raccourci se déclenche sur
  la touche A, pas sur Q** : Windows enregistre une touche virtuelle, que Tinydial tire de
  la disposition courante (journal : `shortcut volume_up: key KeyQ gives KeyA on this
  keyboard layout`). Une touche de signe sans équivalent connu (la touche « ! » de
  l'AZERTY) peut être refusée : noter. Si l'utilisateur a deux dispositions (Win +
  Espace), changer, puis rouvrir le menu et les Réglages : les noms suivent. Noms des
  touches : Espace, Entrée, Échap, Suppr, Origine, Pg préc… (une seule liste pour les
  Réglages et le menu, choix de l'utilisateur, C).
- **Copier-coller** : WebView2 le gère sans menu Édition. Sélectionner l'adresse IP
  d'une Sonos (onglet Lecteurs), Ctrl + C, puis la coller dans le Bloc-notes.
- **Lancement au démarrage** (avec la version **installée**, C4 ; depuis le dossier
  `target`, l'interrupteur est grisé et rien n'est écrit : le vérifier aussi, la clé
  ci-dessous ne doit pas apparaître) :
  1. après la première action réussie, la valeur `Tinydial` existe dans
     `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, entre guillemets
     (`reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v Tinydial`) ;
  2. l'interrupteur des Réglages l'enlève et la remet ;
  3. la désactiver dans le Gestionnaire des tâches (onglet « Applications de
     démarrage »), puis rouvrir les Réglages : l'interrupteur est éteint (l'état de
     l'OS l'emporte) ;
  4. une déconnexion et reconnexion avec l'interrupteur allumé : Tinydial démarre seul.
- **Mémoire de WebView2** : avec C4 (voir plus haut), aux trois moments.

### Veille, verrouillage, réseau (`system/windows.rs`)
Avec `RUST_LOG=tinydial=debug` ; au démarrage, le journal dit `watching sleep, wake,
session lock and network changes`.
- **Veille** (geste) : mettre le PC en veille quelques minutes, puis le réveiller. Le
  journal montre `system: Sleep`, `system: Wake`, puis une découverte et
  `players: …` ; les Sonos sont là sans relancer Tinydial. Noter le type de veille
  (`powercfg /a` : S3 ou « Veille moderne » S0) : en veille moderne, Windows peut ne
  pas envoyer les mêmes messages ; si `system: Sleep` ne vient pas, le noter (le
  changement de réseau au réveil relance quand même la découverte).
- **Verrouillage** (geste) : Windows + L une minute, puis déverrouiller :
  `system: Lock` puis `system: Unlock`, une seule fois chacun, et pas de lecture entre
  les deux (pas de ligne `status of …` dans le journal). Si l'utilisateur a un second compte :
  changer d'utilisateur et revenir (même résultat).
- **Réseau** (geste, avec le C3) : couper le Wi-Fi puis le rallumer :
  `system: NetworkChanged` (une rafale), puis 2 s après le dernier,
  `network changed: discovery and refresh` ; « Sonos injoignable » entre les deux,
  puis les Sonos reviennent seules. Noter les rafales parasites (cartes virtuelles,
  VPN) au repos.

### Langue (§1 *Langues*)
- **Français** (tout du long) : au lancement, le journal dit `language: fr (system:
  fr-FR…)` ; noter la liste entière. Tous les textes en français : menu, bulle,
  erreurs, fenêtre Réglages (« Tinydial — Réglages »), « 45 % » avec une espace fine
  (menu et bulle), raccourcis « Ctrl+Alt+Maj+→ ». Un texte en anglais ou en dur dans le
  code Windows : le corriger dans la table de `messages.rs`.
- **Anglais** (facultatif, à proposer à l'utilisateur, jamais imposé) : ajouter
  l'anglais comme langue d'affichage de Windows, puis le retirer. C'est réversible, mais
  cela demande de télécharger le module linguistique (s'il n'est pas déjà là) et de se
  **déconnecter deux fois**, ce qui ferme Claude Code. Impossible sur une édition
  « Famille unilingue » (le noter et passer).
  1. Avant : noter la langue d'affichage et la liste des langues
     (`powershell -NoProfile -Command "Get-WinUserLanguageList | Select LanguageTag"`),
     pour tout remettre comme avant. Écrire où on en est dans `C-PC-REPORT.md` et
     commiter les résultats : la session s'arrête à la déconnexion.
  2. L'utilisateur : Paramètres → Heure et langue → Langue et région → Ajouter une
     langue → English (United States), cocher « Définir comme langue d'affichage de
     Windows », puis se déconnecter et se reconnecter. Il relance la session avec
     `claude --continue` dans le dossier du dépôt.
  3. Avec Tinydial : `language: en (system: en-US, fr-FR…)` ; le menu (« Looking for
     players… » au lancement, puis « Previous Ctrl+Alt+Shift+← », « Pause
     Ctrl+Alt+Shift+Space », « Next Ctrl+Alt+Shift+→ », « Settings… », « Open Log »,
     « Tinydial 0.1.0 — Check for Updates », « Quit » ; `--tray-remote` : `view playing`
     → « Arc Ultra + One (Sonos) · 45% », `view noplayer` → « No player found »,
     `view error` → « Error: Can't reach Sonos ») ; la bulle (`--osd-remote` :
     `volume 45` → « 45% », `play` → « Playing », `pause` → « Paused »,
     `error SonosUnreachable` → « Can't reach Sonos ») ; la fenêtre Réglages
     (« Tinydial — Settings », onglets en anglais, « Ctrl + Alt + Shift + ↑ »). Captures dans
     `build-pc/`. Si
     l'installeur est construit, l'ouvrir : il doit être en anglais (l'annuler au premier
     écran).
  4. Remettre : langue d'affichage française, déconnexion et reconnexion, puis retirer
     l'anglais s'il n'était pas là avant. Relancer Tinydial : `language: fr` à nouveau.

### Après les points : la journée d'usage réel
C5 (une journée de pilotage au quotidien) viendra ensuite : ne la commence pas, mais
note ce qui gênerait au quotidien.
