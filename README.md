# Centre PC

Application de bureau Rust pour Windows 11 avec mesures de performance, overlay en jeu, réticule et réglages par moniteur.

Télécharge `Centre-PC-Setup.exe` depuis les [Releases GitHub](https://github.com/ushiiiro/centre-pc-/releases/latest). L’installation est propre au compte Windows. L’application installée vérifie une fois au démarrage la dernière version stable et, si elle est plus récente, télécharge et vérifie l’installateur avant de se relancer. La version utilisée figure dans le volet de navigation.

## Compiler et lancer

```powershell
cargo build --locked
.\target\debug\desktop-app.exe
```

La version de développement trouve PresentMon dans `tools/presentmon`. Si tu déplaces l’exécutable, conserve ce dossier et sa licence à côté de lui.

## Écrans et profils

Dans **Écrans**, règle la luminosité matérielle, le contraste et l’éclat numérique NVIDIA disponibles, puis utilise **Appliquer**. Ajoute les horaires de luminosité et les transitions sur chaque écran concerné.

Sur la fiche de l’écran relié à la console, sélectionne **HDMI 1** ou **HDMI 2** dans **Entrée vidéo**, puis clique sur **Changer d’entrée**. Si Windows perd l’accès à l’écran une fois sur HDMI, sélectionne de nouveau **DisplayPort** dans le menu physique du moniteur.

Dans **Profils**, associe un nom d’exécutable comme `jeu.exe` à des réglages par écran. Clique sur **Enregistrer les plannings et profils** pour activer les changements. Centre PC applique les profils prioritaires pendant que les jeux concernés tournent et reprend le planning à leur fermeture.

Le [guide des écrans et profils](docs/integration-luminosite.md) détaille les horaires et les API Rust.

## Overlay

Dans **Overlay**, choisis la fenêtre d’un jeu fenêtré ou sans bordure. Coche les mesures à afficher et règle la position, la taille et l’opacité. Dans **Couleurs des indicateurs**, choisis séparément la couleur du libellé et celle de la valeur. L’onglet **Réticule** permet de personnaliser le viseur sur la même fenêtre. Chaque éditeur possède son bouton d’enregistrement.

## Températures et audio

Dans **Performances**, les températures actuelles, minimales et maximales couvrent la session en cours. Sous Windows, la sonde CPU utilise le service local de FanControl lorsqu’il est actif. Les mesures GPU proviennent de NVIDIA NVML.

Dans **Audio**, les applications apparaissent lorsqu’elles ont une session audio Windows. Le volume et **Muet** agissent sur les flux de lecture. **Entrée** et **Sortie** règlent les périphériques préférés de chaque application. Certains flux actifs doivent être rouverts pour utiliser la nouvelle préférence.

## Zone de notification Windows

Dans **Paramètres**, active **Démarrer avec Windows** pour lancer Centre PC dans la zone de notification à l’ouverture de ta session. L’option est désactivée par défaut.

Le clic gauche sur l’icône **Centre PC** ouvre la fenêtre principale centrée, sur un quart de la surface utile du moniteur. La croix la masque dans la zone de notification. Le clic droit ouvre les **Réglages rapides**, depuis lesquels **Ouvrir Centre PC** restaure la fenêtre et **Quitter** arrête le programme.

Les interrupteurs **Overlay**, **Performances** et **Réticule** partagent les mêmes réglages que la fenêtre principale. **Overlay** suspend les deux éléments en jeu et conserve leurs préférences. Dans **Écrans**, chaque moniteur a sa propre section. La hauteur du panneau suit les sections affichées et le défilement prend le relais quand le contenu dépasse la hauteur disponible. Le panneau retrouve les sections ouvertes et la position du défilement à la prochaine ouverture. L’entrée vidéo n’est modifiée qu’après un clic sur **Changer d’entrée**. Le panneau propose les ports HDMI et DisplayPort annoncés par l’écran.

Quand Windows expose le bouton de volume séparément, son clic gauche ouvre ou ferme le mélangeur Centre PC au-dessus de l’icône. Le volume de chaque application change pendant le glissement du curseur. Échap et un clic à l’extérieur ferment aussi le mélangeur. L’interception se règle dans **Paramètres**. Les boutons réseau et batterie ainsi que **Win + A** ouvrent les paramètres rapides Windows.

## Tests

```powershell
cargo check --locked -j 1
cargo test --locked -j 1
cargo build --release --locked -j 1
```
