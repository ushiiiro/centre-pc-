# Luminosité et profils par écran

Dans **Écrans**, chaque écran détecté affiche ses niveaux matériels disponibles. Déplace un curseur, puis clique sur **Appliquer** pour transmettre la nouvelle valeur. Pour revenir au niveau NVIDIA par défaut, prépare la valeur proposée puis applique-la. Les réglages automatiques actifs sont signalés à côté des commandes concernées.

Pour passer à la console, choisis son port dans **Entrée vidéo** sur la fiche du moniteur concerné et clique sur **Changer d’entrée**. Centre PC envoie la commande DDC/CI `0x60` à ce moniteur après avoir revérifié son identité Windows. La liste montre les ports annoncés par l’écran lorsqu’il les fournit. Windows peut perdre la communication DDC/CI en quittant l’entrée du PC. Dans ce cas, utilise le menu physique de l’écran pour revenir à DisplayPort. [Commandes DDC/CI sous Windows](https://learn.microsoft.com/en-us/windows/win32/monitor/using-the-low-level-monitor-configuration-functions)

Déplie **Planning de luminosité** sur l’écran voulu, ajoute des heures locales `HH:MM` et renseigne les niveaux et les durées de transition. Clique sur **Enregistrer les plannings et profils**. La transition commence à l’heure indiquée. Elle est raccourcie si l’horaire suivant arrive avant sa fin.

Dans **Profils**, ajoute un profil nommé, une priorité et le nom de l’exécutable du jeu, par exemple `jeu.exe`. Ajoute les réglages optionnels de luminosité, contraste et éclat numérique pour les écrans concernés, puis enregistre. Centre PC sélectionne le profil correspondant dont la priorité est la plus haute. En cas d’égalité, l’ordre affiché dans l’onglet départage les profils. Après la fermeture du jeu, la luminosité suit de nouveau le planning avec une reprise progressive de 20 secondes. Sans planning sur cet écran, elle reprend la valeur lue avant le profil. Le contraste et l’éclat numérique reprennent également leurs valeurs précédentes.

Centre PC surveille les jeux et les écrans tant que l’application est ouverte. Les réglages sont conservés dans `%LOCALAPPDATA%/Centre PC/ecrans.json`. Windows peut créer un autre identifiant de moniteur si tu changes de port. L’interface indique les sorties qui ne peuvent pas être associées à un identifiant unique.

## Modules Rust

`desktop_app::screen_control::ScreenControl` fournit `show_screens` et `show_profiles` pour les intégrer dans la fenêtre egui. Le contrôleur possède un thread de fond qui applique les commandes, recherche les jeux actifs et réénumère les écrans environ toutes les dix secondes. `desktop_app::screen_profiles::select_profile` sélectionne le profil par exécutable et `ScreenProfile::settings_for` retrouve les réglages du moniteur.

Le calcul des horaires et du retour progressif après un jeu est disponible dans `desktop_app::brightness_schedule`. Ce module Rust fonctionne sans dépendance système.

1. Construire un `BrightnessSchedule` par identifiant stable de moniteur, à partir de ses `SchedulePoint`. Un point indique une heure, un niveau de 0 à 100 % et une durée de transition en secondes. Le planning trie les points et rejette les heures en double.
2. Créer un `BrightnessControl` pour chaque planning. En fonctionnement, lire le niveau avec `level_at(heure_locale, Instant::now())`. La transition commence à l’heure enregistrée et se poursuit après minuit si nécessaire.
3. Lorsque le moteur de profils choisit un niveau pour cet écran, appeler `set_profile(Some(niveau), None, instant, duree)`. À la fermeture du dernier jeu prioritaire, appeler `set_profile(None, niveau_actuel_si_connu, instant, duree)`. Le niveau cible est recalculé selon l’heure locale à chaque lecture.
4. Appliquer le nouveau niveau via la commande matérielle de l’écran, lorsque la valeur a changé.

Après une sortie de veille, une reconnexion ou un changement d’heure, la prochaine lecture doit utiliser l’heure locale courante. Identifie les moniteurs de façon stable pour garder leur réglage individuel.

`cargo test --lib` exécute les tests du planning via la bibliothèque. Le même fichier peut être vérifié avec `rustc --edition 2021 --test src/brightness_schedule.rs`.

## Relier le réglage matériel

Sur Windows, `desktop_app::display_ddc::connected_monitors()` fournit les moniteurs physiques et les écrans Windows dont l’accès a échoué. Utiliser `brightness()?.percent()` et `contrast()?.percent()` pour lire les valeurs, puis `set_brightness(niveau)` et `set_contrast(niveau)` pour les modifier. Chaque commande s’applique au moniteur qui la reçoit. Un réglage égal à la valeur matérielle actuelle évite une écriture.

- Énumérer et piloter les moniteurs dans le même thread de travail. Réutiliser les descripteurs pendant leur durée de vie et réénumérer après un changement de topologie ou une reconnexion.
- Relier le nom GDI `display_device()` à l’identité de `stable_id()` lorsqu’elle est disponible. `stable_display_id()` permet de contrôler de nouveau ce lien avant l’application d’un réglage.
- Afficher l’état réel en cas d’erreur. La lecture a fonctionné sur deux moniteurs de ce PC pour la luminosité et le contraste. Un troisième affichage Windows a renvoyé un descripteur non exploitable.

Pour le diagnostic en lecture seule, exécuter `cargo test --lib probes_connected_monitors_without_writing -- --ignored --nocapture` depuis une session Windows avec des écrans actifs.

## Éclat numérique NVIDIA

Chaque sortie NVIDIA compatible présente son niveau actuel, un curseur et le bouton **Appliquer**. Le bouton de valeur par défaut prépare le curseur. L’écriture manuelle passe ensuite par **Appliquer**.

Le module `desktop_app::nvidia_vibrance` charge le pilote installé dans System32. Il associe le nom GDI courant à l’identifiant NVIDIA de la sortie et vérifie cet identifiant avant toute écriture. Pour les profils, réutiliser `DigitalVibrance::display`, puis `read`, `set_percent` ou `reset`. Résoudre à nouveau la sortie après une reconnexion. L’interface signale les sorties indisponibles et les sélections partagées quand leur ambiguïté est détectable.

Le réglage dépend des points d’entrée privés DVC Ex de NVAPI. La [table du SDK NVIDIA](https://github.com/NVIDIA/nvapi/blob/main/nvapi_interface.h) documente la résolution de l’identifiant de sortie, tandis que [les signatures DVC Ex](https://github.com/falahati/NvAPIWrapper/blob/master/NvAPIWrapper/Native/Delegates/Display.cs) décrivent la structure des appels. [Panneau NVIDIA](https://www.nvidia.com/content/Control-Panel-Help/vLatest/en-us/mergedProjects/Display/To_use_Digital_Vibrance_to_make_your_desktop_colors_richer.htm)

Le diagnostic sur ce PC a lu trois sorties NVIDIA. Le test d’écriture a fait passer le premier écran de 50 % à 51 %, puis a restauré 50 %. Les réglages des deux autres sorties sont restés identiques.
