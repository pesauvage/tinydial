# Design (jalon D, tâche D1)

Propositions à valider : logo, icône du tray, et la page de revue qui montre aussi
l’OSD, le menu et la fenêtre Réglages.

## Contenu
- `gen_icons.py` : génère tous les SVG ci-dessous (stdlib, `python3 -I design/gen_icons.py`
  depuis la racine du dépôt). La géométrie est dans le script : le modifier puis relancer.
- `logo/` : icône de l’app, 4 concepts, canevas de 1024 px.
  - `logo-N-…-macos-light.svg`, `-macos-dark.svg` : squircle macOS (apparences claire et
    sombre) ;
  - `logo-N-…-windows.svg` : Windows, sans plaque (l’objet sert de silhouette).
- `tray/` : glyphes monochromes sur une grille de 16, en noir (image « template » macOS ;
  recolorés en foncé et en clair pour Windows).
  - `tray-Na.svg` contour, `tray-Nb.svg` plein ;
  - `-p1` : pastille d’erreur monochrome, `-p2` : pastille orange.
- `review/` : les pages de revue, des fichiers HTML locaux qui marchent sans réseau.
  - `iter3.html` : itération en cours (3), les options retenues à leurs valeurs et ce
    qui reste à trancher. Les bulles macOS y sont dessinées par une simulation du verre
    Liquid Glass en canvas. L’itération 2 est dans l’historique git (commit `2b443d7`).
  - `iter1.html` : itération 1, toutes les options.
  - `python3 -I design/review/build.py [DOSSIER] [CAPTURES]` écrit `index.html`
    (itération en cours) et `iter1.html` dans `DOSSIER` (par défaut `design/review/out/`, ignoré
    par git), avec les SVG intégrés. `CAPTURES` contient `today_*.jpg` (captures de
    l’OSD actuel, hors dépôt), copiées dans `DOSSIER/img/`.

## Concepts de logo
Retenus à l’itération 1 : **Logo-2** (`molette`) et l’icône de tray **Tray-2b**
(`tray-2b.svg`, pastille `tray-2b-p1.svg`).

1. `touche-molette` : une touche de clavier dont la légende est une molette de volume.
2. `molette` : un potentiomètre vu de dessus, avec sa graduation.
3. `cmd-molette` : le signe ⌘ avec une molette au centre.
4. `molette-fleches` : une molette au-dessus des touches ← ↓ →.

Ni vert Spotify, ni ondes en cercle, ni marque Sonos : l’icône est en gris et aluminium,
sans couleur signature. La couleur vient de l’accent du système (variante « Teinté » de
macOS 26).

## Icônes en place (D4)
Fichiers de `src-tauri/icons/`, régénérés ainsi depuis la racine du dépôt :
- tray (image *template*, `tray-icon` l'affiche à 18 pt de haut ; l'app charge la
  version 36 px, nette en Retina) :
  `rsvg-convert -w 36 -h 36 design/tray/tray-2b.svg -o src-tauri/icons/tray-36.png`,
  idem en 18 px, et `tray-2b-p1.svg` pour `tray-badge-18.png` et `tray-badge-36.png`
  (pastille d'erreur, affichée par D2) ;
- app macOS : `rsvg-convert -w 1024 -h 1024 design/logo/logo-2-molette-macos-light.svg
  -o src-tauri/icons/app-icon.png`, puis `npx tauri icon src-tauri/icons/app-icon.png
  -o DOSSIER_TEMPORAIRE` ; en garder `icon.icns`, `icon.png`, `32x32.png`, `64x64.png`,
  `128x128.png` et `128x128@2x.png` (pas les dossiers `android/`, `ios/` ni les
  `Square*.png`) ;
- app Windows : même chose depuis `logo-2-molette-windows.svg`, en ne gardant que
  `icon.ico`.

Icône du tray qui montre le volume (D2) : `gen_icons.py` écrit aussi
`tray/volume/` (`none.svg`, la molette fixe ; `v000.svg` à `v100.svg`, par crans de
10 % ; `warning.svg`, le triangle que l'app dessine en orange à la place de la
molette en cas d'erreur). Rendu, depuis la racine du dépôt :
`for f in design/tray/volume/*.svg; do n=$(basename $f .svg); rsvg-convert -w 18 -h 18
$f -o src-tauri/icons/tray/$n.png; rsvg-convert -w 36 -h 36 $f -o
src-tauri/icons/tray/$n@2x.png; done`. L'app charge les deux tailles dans la même
image (18 px pour un écran non Retina, 36 px pour Retina).

Sous Windows (C), les mêmes images en noir, une bande par taille de la zone de
notification (16, 20, 24, 32, 40 et 48 px, de 100 % à 300 %) :
`src-tauri/icons/windows-tray/volume-N.png`, 13 cases de N × N px dans l'ordre `none`,
`v000` à `v100`, `warning`. L'app les teint (blanc sur une barre des tâches sombre,
noir sur une claire, le triangle en orange) et efface la molette sous le triangle.
Rendu, depuis la racine du dépôt (bash) :
`for s in 16 20 24 32 40 48; do cells=(); for n in none v000 v010 v020 v030 v040 v050
v060 v070 v080 v090 v100 warning; do rsvg-convert -w $s -h $s design/tray/volume/$n.svg
-o /tmp/$n-$s.png; cells+=(/tmp/$n-$s.png); done; magick "${cells[@]}" -background none
+append +repage -define png:color-type=6 src-tauri/icons/windows-tray/volume-$s.png;
done`.

Le `.icns` n'a qu'une variante (claire) : les variantes sombre et « Teinté » de
macOS 26 demandent un fichier Icon Composer, laissé pour plus tard.
