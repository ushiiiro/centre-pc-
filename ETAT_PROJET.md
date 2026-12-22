# État du projet Desktop App

## Étape courante
Prototype Rust compilable. La fenêtre affiche les métriques disponibles, les réglages DDC/CI et NVIDIA, et les deux éditeurs Overlay et Réticule.

## Intégrations testées
- Interface avec eframe/egui
- Structure de base du projet
- Dépendances nvml-wrapper et ddc ajoutées
- Superposition Win32 contrôlée sur une fenêtre Direct3D, avec passage des clics et mesure des FPS par PresentMon.

## Commandes utiles
- `cargo build` - Compiler le projet
- `cargo run` - Exécuter le projet

## Prochaine action
L’Atelier a réalisé le sélecteur de profils par exécutable et priorité dans `src/screen_profiles.rs`. Le service `src/screen_control.rs` relie les profils, les horaires et le changement d’entrée à l’onglet Écrans.

## Corrections apportées
- Les métriques CPU et RAM utilisent une instance persistante de sysinfo. Les mesures GPU et VRAM viennent de NVML.
- La collecte système tourne en arrière-plan. Les FPS viennent de PresentMon pour la fenêtre sélectionnée.
- La luminosité lue dans l’onglet Profils vient du module DDC/CI. Un moniteur inaccessible renvoie une indication d’indisponibilité.

## Coordination avec Codex

- Le travail en cours sur les métriques et la boucle de rendu reste dans `src/main.rs` et `src/metrics.rs`.
- Codex a fourni `src/brightness_schedule.rs`, exposé par `src/lib.rs`. Les sept tests ciblés passent. Voir `docs/integration-luminosite.md` pour le relier aux écrans et profils après les métriques.
- Codex a ajouté `src/display_ddc.rs` pour la luminosité et le contraste par moniteur. Deux écrans répondent en lecture sur ce PC. Voir `docs/integration-luminosite.md` pour raccorder ce module à la fenêtre et aux profils.
- Codex a ajouté le réglage NVIDIA dans `src/nvidia_vibrance.rs` et `src/vibrance_panel.rs`. Conserver `desktop_app::vibrance_panel::show(ui)` dans la branche Écrans de `main.rs`. Le test sur ce PC a modifié la première sortie de 50 à 51 %, puis restauré sa valeur. Les deux autres sorties sont restées identiques.
- La compilation de l’exécutable a été rétablie. La collecte CPU, GPU, RAM et VRAM tourne en arrière-plan et la lecture de luminosité réutilise le module DDC/CI.
- `cargo check`, `cargo test` (15 tests unitaires) et `cargo build` passent. La version de développement démarre sous Windows et l’onglet Écrans affiche les trois sorties NVIDIA détectées.
- Codex a finalisé les curseurs DDC/CI de luminosité et de contraste dans `src/vibrance_panel.rs`, avec état par réglage et validation explicite. L’Éclat numérique NVIDIA est indépendant de la disponibilité de DDC/CI.
- `src/reticle_editor.rs` ajoute l’aperçu déplaçable du réticule, les formes croix, point et cercle et l’enregistrement local dans `%LOCALAPPDATA%/Centre PC/reticule.json`.
- `cargo check`, `cargo test` (18 tests unitaires) et `cargo build` passent après ces changements.

## Overlay en jeu

- Sélectionner la fenêtre dans l’onglet Overlay, régler les indicateurs, la position, la taille et l’opacité, puis revenir au jeu en mode fenêtré ou sans bordure. Le plein écran exclusif peut masquer la superposition.
- Le réticule utilise les réglages de son éditeur pour cette même fenêtre. Les deux éléments se masquent quand le jeu quitte le premier plan. Le bouton Enregistrer conserve les réglages de chaque éditeur dans `%LOCALAPPDATA%/Centre PC`.
- Distribuer `tools/presentmon/PresentMon-2.6.1-x64.exe` et sa licence dans `tools/presentmon` à côté de l’exécutable Centre PC. En développement, Centre PC retrouve aussi l’outil dans le projet.

## Résultat actuel
- Tous les modules de gestion de profils par écran, de planification de luminosité, de contrôle DDC/CI et de vibrance NVIDIA sont maintenant intégrés.
- L’onglet **Écrans** affiche chaque moniteur avec ses réglages actuels et un bouton **Appliquer** qui applique les changements.
- La topologie des moniteurs est mise à jour à chaque clic sur **Actualiser les écrans**.
- Le sélecteur **Entrée vidéo** et le bouton **Changer d’entrée** pilotent la source matérielle du moniteur identifié. Le diagnostic en lecture seule a confirmé que l’Alienware annonce DisplayPort 1, HDMI 1 et HDMI 2.
- La compilation release et les 37 tests automatisés passent. Le diagnostic matériel a vérifié la liste des ports en lecture seule. Le basculement vers une console reste à essayer sur le moniteur.

---
