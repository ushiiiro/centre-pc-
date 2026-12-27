# Centre PC

**Un tableau de bord Windows 11 pour les performances, le son et les écrans.** Surveille ton PC, règle le volume de chaque application et garde tes indicateurs à l’écran pendant une partie.

[![Dernière version](https://img.shields.io/github/v/release/ushiiiro/centre-pc-?label=Version&color=2b4a69)](https://github.com/ushiiiro/centre-pc-/releases/latest)

**[Télécharger l’installateur Windows (.exe)](https://github.com/ushiiiro/centre-pc-/releases/latest/download/Centre-PC-Setup.exe)** · [Notes de version](https://github.com/ushiiiro/centre-pc-/releases/latest)

![Accueil de Centre PC 0.3.0 en thème sombre, avec jauges système et historique](docs/screenshots/accueil.png)

## En images

| Mélangeur audio | Overlay en jeu | Réticule |
| --- | --- | --- |
| [![Volume et périphériques par application](docs/screenshots/audio.png)](docs/screenshots/audio.png) | [![Sélection de la fenêtre et personnalisation des indicateurs](docs/screenshots/overlay.png)](docs/screenshots/overlay.png) | [![Aperçu du réticule en forme de croix](docs/screenshots/reticule.png)](docs/screenshots/reticule.png) |
| Règle le volume, coupe le son et choisis les périphériques de chaque application. | Affiche les FPS et les mesures matérielles dans les jeux en mode fenêtré ou sans bordure. | Choisis une croix, un point ou un cercle, puis règle son apparence. |

L’accueil ci-dessus présente la v0.3.0. Les vignettes du mélangeur, de l’overlay et du réticule montrent ces fonctions dans la v0.2.4. Clique sur une vignette pour l’agrandir.

Centre PC suit automatiquement le thème clair ou sombre de Windows.

## Premiers pas

1. Lance **Centre-PC-Setup.exe**. L’installation se fait pour ton compte Windows.
2. Ouvre **Centre PC** depuis le menu Démarrer. Les **Réglages rapides** sont accessibles par clic droit sur son icône près de l’horloge.
3. Pour le retrouver automatiquement à chaque ouverture de session, active **Réglages → Démarrer avec Windows**.
4. Pour mesurer les FPS, ouvre **Overlay**, choisis la fenêtre du jeu et coche **FPS**. PresentMon est inclus dans l’installateur. Si le jeu recouvre l’overlay en plein écran exclusif, passe en **Fenêtré sans bordure**.

La version installée apparaît dans le volet de navigation. Centre PC vérifie une fois à chaque lancement si une nouvelle version stable est disponible. Lorsqu’une mise à jour est trouvée, il télécharge et vérifie l’installateur avant de l’exécuter et de se relancer.

## Écrans et profils

Dans **Écrans**, règle la luminosité matérielle, le contraste et l’éclat numérique NVIDIA disponibles, puis utilise **Appliquer**. Ajoute les horaires de luminosité et les transitions sur chaque écran concerné.

Sur la fiche de l’écran relié à la console, sélectionne **HDMI 1** ou **HDMI 2** dans **Entrée vidéo**, puis clique sur **Changer d’entrée**. Si Windows perd l’accès à l’écran une fois sur HDMI, sélectionne de nouveau **DisplayPort** dans le menu physique du moniteur.

Dans **Profils**, associe un nom d’exécutable comme `jeu.exe` à des réglages par écran. Clique sur **Enregistrer les plannings et profils** pour activer les changements. Centre PC applique les profils prioritaires pendant que les jeux concernés tournent et reprend le planning à leur fermeture.

Le [guide des écrans et profils](docs/integration-luminosite.md) détaille les horaires et les API Rust.

## Overlay

Dans **Overlay**, choisis la fenêtre d’un jeu fenêtré ou sans bordure. Coche les mesures à afficher et règle la position, la taille et l’opacité. Dans **Couleurs des indicateurs**, choisis séparément la couleur du libellé et celle de la valeur. L’onglet **Réticule** permet de personnaliser le viseur sur la même fenêtre. Chaque éditeur possède son bouton d’enregistrement.

## Températures et audio

Dans **Accueil**, les températures actuelles, minimales et maximales couvrent la session en cours. Sous Windows, la sonde CPU utilise le service local de FanControl lorsqu’il est actif. Les mesures GPU proviennent de NVIDIA NVML.

Dans **Audio**, les applications apparaissent lorsqu’elles ont une session audio Windows. Le volume et **Muet** agissent sur les flux de lecture. **Entrée** et **Sortie** règlent les périphériques préférés de chaque application. Certains flux actifs doivent être rouverts pour utiliser la nouvelle préférence.

## Zone de notification Windows

Dans **Réglages**, active **Démarrer avec Windows** pour lancer Centre PC dans la zone de notification à l’ouverture de ta session. L’option est désactivée par défaut.

Le clic gauche sur l’icône **Centre PC** ouvre la fenêtre principale centrée, sur un quart environ de la surface utile du moniteur, selon la taille de l’écran. La croix la masque dans la zone de notification. Le clic droit ouvre les **Réglages rapides**, depuis lesquels **Ouvrir Centre PC** restaure la fenêtre et **Quitter** arrête le programme.

Les interrupteurs **Overlay**, **Performances** et **Réticule** partagent les mêmes réglages que la fenêtre principale. **Overlay** suspend les deux éléments en jeu et conserve leurs préférences. Dans **Écrans**, chaque moniteur a sa propre section. La hauteur du panneau suit les sections affichées et le défilement prend le relais quand le contenu dépasse la hauteur disponible. Le panneau retrouve les sections ouvertes et la position du défilement à la prochaine ouverture. Le bouton **Changer d’entrée** demande une confirmation avant de modifier l’entrée vidéo. Le panneau propose les ports HDMI et DisplayPort annoncés par l’écran.

Quand Windows expose le bouton de volume séparément, son clic gauche ouvre ou ferme le mélangeur Centre PC au-dessus de l’icône. Le volume de chaque application change pendant le glissement du curseur. Échap et un clic à l’extérieur ferment aussi le mélangeur. L’interception se règle dans **Réglages**. Les boutons réseau et batterie ainsi que **Win + A** ouvrent les paramètres rapides Windows.

## Compiler et lancer

```powershell
cargo build --locked
.\target\debug\desktop-app.exe
```

La version de développement trouve PresentMon dans `tools/presentmon`. Si tu déplaces l’exécutable, conserve ce dossier et sa licence à côté de lui.

## Tests

```powershell
cargo check --locked -j 1
cargo test --locked -j 1
cargo build --release --locked -j 1
```

## Licence

Copyright (c) 2026 ushiiiro. Tous droits réservés (All Rights Reserved). Voir [LICENSE.txt](LICENSE.txt). PresentMon garde [sa propre licence](tools/presentmon/LICENSE.txt).
