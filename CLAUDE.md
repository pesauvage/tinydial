# Tinydial : notes pour Claude

App de barre de menu (macOS) / zone de notification (Windows) qui pilote la musique
(app Spotify locale, Sonos, API Spotify en option) par raccourcis clavier globaux.
Rust + Tauri v2, OSD natif (AppKit / Win32).

Elle s'appelait **SCVC** jusqu'à la tâche F0 (§9). Les dossiers locaux (`SCVC`,
`SCVC-milestone-*`) et les branches gardent l'ancien nom : ne pas les renommer.
Données : `~/Library/Application Support/Tinydial/` (journal dans `logs/tinydial.log`) ;
au lancement, l'app reprend l'ancien dossier `SCVC/` s'il existe et que le nouveau
n'existe pas.

## Règles
- **On échange en français** avec l'utilisateur. Code, commentaires et messages de
  commit en anglais ; `SPEC.md` en français ; README en anglais (choix de
  l'utilisateur en F1).
- **`SPEC.md` est la source de vérité.** Le §9 découpe le travail en jalons et tâches,
  chacune avec un critère « terminé » et un statut (⏳ / 🔄 / ✅). Chaque décision
  produit, chaque résultat de test et chaque changement de statut va dans la spec, dans
  le même commit que le code.
- **Git** : branche principale `dev`. Travailler sur une branche par jalon. Commits en
  anglais à l'impératif, comme l'historique. Ne jamais pousser ni fusionner sans accord
  explicite de l'utilisateur.
- Une décision produit qui n'est pas dans la spec revient à l'utilisateur : poser la
  question avec une recommandation.

## Build et tests
- `cd src-tauri && cargo build && cargo test`. Clippy n'est pas installé.
- `cargo run` lance l'app. **Instance unique** : arrêter l'instance en cours avant d'en
  relancer une (`pgrep -x tinydial`, pas `-f`), sinon la seconde ne fait qu'ouvrir les
  Réglages de la première.
- Outils OSD : `cargo run -- --osd-demo` (toutes les bulles), `--osd-ramp`
  (touche Volume + maintenue simulée), `--osd-preview [LARGEUR VITESSE]` (l'aperçu
  des curseurs des Réglages, ou un balayage des deux) et `--osd-remote FICHIER`
  (macOS : la bulle pilotée par des commandes écrites dans le fichier, pour les
  captures ; liste dans `dev.rs`).
- Outil du tray : `cargo run -- --tray-remote FICHIER` (macOS) : le menu et l'icône dans
  des états simulés (`view noplayer`, `view connect`, `volume 30`, `error …`, `osd off`),
  `drift mute` (inverse une coche dans AppKit seulement), `locate` (position de l'icône,
  taille du menu sans l'ouvrir, et son image dans `FICHIER.png` : le gestionnaire de barre des menus de l'utilisateur
  la cache à `screencapture`) et `open SECONDES`, qui ouvre le menu et donne son cadre
  pour `screencapture -R`. **Un menu ouvert prend la souris et le clavier** : prévenir
  l'utilisateur et attendre son accord avant tout `open`.
- Langue : Tinydial suit celle du système (§1 *Langues*). Pour le voir en anglais, ajouter
  `-AppleLanguages '(en)'` après les arguments (Tinydial seul, rien ne change dans
  le système). Tout texte visible va dans la table de `messages.rs`, en français et en
  anglais.
- Backends sans lancer Tauri : `cargo run -- --sonos-cli discover state vol +5 vol -5`
  (aussi `mute`, `modes`, `shuffle`, `repeat`) et `cargo run -- --spotify-cli state vol
  +5 vol -5 playpause next prev` (macOS et Windows ; aussi `shuffle|repeat [on|off]`).
- Chaîne complète sans clavier (vrai app, vrais lecteurs) :
  `cargo run -- --dev-actions "vol+ vol- playpause playpause next prev"` : les actions
  partent après la découverte ; `vol+*N` simule une touche maintenue, `wait:MS` une
  pause ; aussi `mute`, `shuffle`, `repeat` et `slider:N` (le curseur du menu). Avec
  `RUST_LOG=tinydial=debug`, le log donne la règle de cible, les latences et chaque bulle.

## Windows depuis le Mac
- Compiler : `PATH="$(brew --prefix llvm)/bin:$PATH" XWIN_ACCEPT_LICENSE=1 cargo xwin
  check --target x86_64-pc-windows-msvc` (`llvm-rc` pour la ressource de Tauri ;
  `cargo install cargo-xwin` s'il manque). Depuis C6, un simple `cargo check --target`
  échoue : aws-lc-sys (TLS des mises à jour) compile du C, qui demande les en-têtes du
  SDK de Microsoft que `cargo xwin` télécharge.
- Lier : même commande, `build` au lieu de `check` (et `cargo xwin test --no-run …`).
  Rien ne s'exécute ici.
- Exécuter les tests : la CI (`gh workflow run build.yml --ref <branche>`, accord de
  l'utilisateur pour pousser), étape « Unit tests (Windows) ».
- Tester sur le PC : `.claude/windows-test-brief.md`, résultats dans
  `.claude/windows-test-results.md`.

## Tester sur la machine de l'utilisateur
- Le shell de Claude Code est **sandboxé** : pas de réseau local (la découverte SSDP
  échoue avec `EHOSTUNREACH`), et AppleScript vers Spotify n'y est pas fiable. Tout ce
  qui parle aux Sonos ou à Spotify se lance dans un **panneau Rex** (`rex split`,
  `rex send`, `rex capture`).
- Appareils réels : noter les volumes avant un test et les rétablir après. Ne **jamais**
  lancer Spotify s'il est fermé (`tell application "Spotify"` le lance).
- **Vérifier l'OSD soi-même** au lieu de demander à l'utilisateur :
  - image : `screencapture -x fichier.png`, puis recadrer (`sips -c H W --cropOffset Y X`)
    et regarder l'image ;
  - animation : `screencapture -x -V 6 fichier.mov` pendant `--osd-ramp`, puis ffmpeg
    pour mesurer le mouvement image par image (rangée de pixels en `format=gray`).
- Les raccourcis globaux et les permissions macOS (Automatisation, Réseau local) ne se
  testent qu'avec l'utilisateur : lui donner une liste précise de gestes et de ce qu'il
  doit observer.

## Spikes
`spike/` : scripts Python (stdlib, lancer avec `python3 -I`) qui ont validé l'API
Spotify (`spike.py`), les Sonos en UPnP (`sonos.py`) et l'app Spotify en AppleScript
(`spotify_mac.py`). Résultats au §9, étape 0.
