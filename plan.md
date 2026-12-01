# Plan de migration de SolarSound vers Rust

## Problème et approche

SolarSound est une application de bureau Python/PyQt6 comprenant un lecteur audio/vidéo, une chaîne audio avec spatialisation 5.1 et effets, une gestion de playlists et de bibliothèque, des réglages persistants et des fonctions Windows. Une réécriture directe de l’ensemble serait difficile à valider et risquerait de perdre des comportements établis.

Créer l’application Rust dans le dossier adjacent existant `D:\Code\3_Python\SolarSound\SolarSound-rust`, sans remplacer ni modifier l’application Python. Migrer progressivement vers une application native `egui/eframe`, en gardant les formats de données existants compatibles et en faisant de l’application Python et de ses tests la référence comportementale jusqu’à validation de chaque étape. Viser à terme la parité fonctionnelle complète.

## Périmètre et décisions

- Inclure à terme les fonctions existantes : interface, lecture audio et vidéo, sortie 5.1 et DSP, playlists, recherche/bibliothèque, métadonnées, paramètres, restauration de session, instance unique, ouverture de fichiers et packaging Windows.
- Utiliser `egui/eframe` pour l’interface native.
- Évaluer Symphonia ou FFmpeg pour le décodage audio, CPAL pour la sortie, `lofty` pour les métadonnées, `serde`/`serde_json` pour les données persistantes, et FFmpeg ou GStreamer pour la vidéo. Confirmer les contraintes de formats/licences et la disponibilité Windows avant de figer ces choix dans `Cargo.toml`.
- Conserver les clés et versions JSON reconnues par la version Python, puis tester explicitement l’ouverture, la modification et la sauvegarde des données existantes.
- Garder la version Python intacte comme référence pendant cette migration ; sa suppression ou son remplacement n’est pas dans ce plan.
- Le plan est un artefact de session ; les nouveaux fichiers et le code de migration iront dans le dossier Rust adjacent.

## Phases et critères de sortie

1. **Socle Rust**

   - Créer le crate binaire, les modules initiaux, la configuration de formatage/lint et des tests.
   - Vérifier compilation, tests et lancement d’une fenêtre minimale sous Windows.
2. **Modèle de domaine et compatibilité**

   - Définir les types pour pistes, playlists, session et réglages avec des types Rust explicites.
   - Implémenter lecture/écriture des JSON existants et chemins de données utilisateur Windows.
   - Tester les fixtures exportées par Python, valeurs absentes/anciennes versions et aller-retour de sérialisation sans perte des champs nécessaires.
3. **Moteur audio**

   - Créer le décodeur, les commandes de lecture et la sortie CPAL.
   - Définir et tester le mapping de canaux `FL, FR, C, LFE, SL, SR`.
   - Porter progressivement volume, égaliseur, filtre LFE, spatialisation, rotation et effet vinyle.
   - Préallouer les buffers et éviter les opérations bloquantes dans le callback audio.
   - Valider d’abord WAV et lecture stéréo, ensuite formats supplémentaires, périphériques multicanaux et effets.
4. **Interface et lecture**

   - Créer la fenêtre `egui`, le lecteur, les contrôles de transport et la playlist. Gérer les icones et logo
   - Connecter l’interface au moteur via un canal de commandes/événements ; ne pas accéder au moteur audio depuis le thread UI.
   - Vérifier lecture, pause, arrêt, navigation, volume, glisser-déposer et comportement après erreurs de fichiers ou de périphérique.
5. **Playlists, bibliothèque et métadonnées**

   - Ajouter lecture/écriture des playlists, recherche, scan en arrière-plan, pochettes et extraction des métadonnées.
   - Réimplémenter import de fichiers/dossiers, playlist mixte, tri et détection des pistes déplacées.
   - Comparer les résultats à la logique Python et préserver les formats de playlist déjà utilisés.
6. **Réglages et fonctions système**

   - Migrer les réglages, raccourcis, thèmes, langue, restauration de session et position de lecture.
   - Ajouter l’ouverture de fichiers par arguments, l’association de fichiers si gérée par l’installateur, et l’instance unique/relai de chemins sous Windows.
   - Tester les chemins `%APPDATA%`, le comportement de fermeture et la compatibilité des données préexistantes.
7. **Vidéo**

   - Ajouter décodage et rendu vidéo, sous-titres, vitesse, navigation image par image et synchronisation audio/vidéo.
   - Connecter la piste audio au pipeline partagé quand c’est possible ; documenter les replis si FFmpeg/GStreamer ou un codec est indisponible.
   - Valider des formats représentatifs, le contrôle du volume et la synchronisation, y compris les erreurs de décodage.
8. **Parité, packaging et bascule**

   - Construire une matrice de parité avec les fonctionnalités documentées et les tests Python existants.
   - Ajouter CI Rust (`cargo fmt --check`, `cargo clippy`, `cargo test`) et un build Windows reproductible.
   - Adapter le packaging/installeur et vérifier icône, ressources, associations de fichiers, lancement portable et mise à niveau sans perte des données utilisateur.
   - Ne déclarer la migration complète qu’après validation des critères de parité et tests d’installation/désinstallation sur Windows.

## Considérations

- La sortie 5.1 et le décodage vidéo sont les risques techniques majeurs ; ils doivent être validés tôt sur le matériel et les formats réellement visés.
- Les tests Python existants servent de spécification, pas de tests Rust exécutables tels quels : traduire les cas pertinents en tests Rust et conserver des jeux de données de référence.
- La version Python a des changements de travail non liés ou déjà présents dans `audio/engine.py`, `tests/test_audio_optimizations.py`, `tests/test_engine_spatial.py` et des fichiers `__pycache__`. Ne pas les modifier ni les nettoyer dans le cadre de ce plan.

## Todos suivis

Les étapes du socle, du modèle/compatibilité, de l’audio, de l’interface, des playlists/bibliothèque, des fonctions système, de la vidéo, puis de la validation/packaging sont suivies dans la table SQL de la session, avec leurs prérequis.
