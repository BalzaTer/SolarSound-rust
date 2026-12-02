# Plan de migration de SolarSound vers Rust

## Objectif et règles de migration

SolarSound est une application de bureau Python/PyQt6 comprenant un lecteur
audio/vidéo, une chaîne audio avec spatialisation 5.1 et effets, une gestion de
playlists et de bibliothèque, des réglages persistants et des fonctions
Windows. Ce plan suit la migration vers l’application native
`D:\Code\3_Python\SolarSound\SolarSound-rust` sans remplacer ni modifier
l’application Python.

- La version Python et ses tests restent la référence comportementale jusqu’à
  validation de chaque fonction Rust.
- Préserver les formats de données, les fichiers et les réglages existants.
- Ne cocher une tâche que si l’implémentation et, lorsque cela s’y prête, un
  test ou une vérification concrète existent.
- Une maquette, un contrôle désactivé ou un type de données non relié à
  l’application ne constitue pas une fonctionnalité migrée.
- Les fichiers personnels de l’application Python ne sont pas des fixtures de
  test et ne doivent pas être copiés ou modifiés.

## Légende et état vérifié

- `[x]` réalisé et vérifié ; toute limite importante est indiquée à côté.
- `[ ]` reste à faire.
- `[~]` commencé, mais pas suffisamment complet pour être considéré comme
  terminé.

Vérification du dépôt le **2 décembre 2026** :

- `cargo fmt --check` : réussi.
- `cargo clippy --all-targets --all-features -- -D warnings` : réussi.
- `cargo test` : réussi, **65 tests** (40 bibliothèque, 25 interface).
- La fenêtre native a été lancée sous Windows et montrée en capture. La
  dernière mise à jour des icônes et de la carte « Prochain » compile et passe
  les tests, mais n’a pas encore fait l’objet d’une nouvelle capture d’écran.
- `assets/icons/` contient 41 SVG ; les 41 sont référencés dans l’interface.
  Les deux PNG et l’icône Windows ont aussi été copiés dans `assets/`.
- Le dépôt n’a pas de configuration CI ni de fichiers d’installeur/build
  Windows identifiés. La présence de `target/` ne constitue pas un packaging.

## Phase 1 — Socle Rust

**État : [~] socle fonctionnel ; automatisation CI et configuration de
publication manquantes.**

- [x] Créer le crate binaire et bibliothèque `solarsound` avec `eframe/egui`.
- [x] Organiser le code en modules `audio`, `domain`, `paths`, `persistence`,
  `player` et `ui`.
- [x] Ajouter les dépendances nécessaires et conserver `Cargo.lock`.
- [x] Documenter les commandes `cargo fmt --check`, Clippy et `cargo test` dans
  `README.md`, puis vérifier qu’elles réussissent.
- [x] Ouvrir la fenêtre native sous Windows au moins une fois.
- [ ] Ajouter une CI qui exécute formatage, Clippy et tests à chaque changement.
- [ ] Ajouter un build Windows reproductible, distinct d’un build local de
  développement.
- [ ] Décider si des fichiers `rustfmt.toml` et `clippy.toml` sont nécessaires ;
  les options par défaut sont actuellement utilisées.

**Critère de sortie restant :** la CI et le build Windows doivent tourner sur un
environnement propre et produire des résultats récupérables.

## Phase 2 — Modèle de domaine et compatibilité

**État : [~] session et playlists Python chargées au démarrage ; fixtures Python
réelles et édition des playlists manquantes.**

- [x] Définir les types `Track`, playlists, dossiers, session et état de fenêtre
  dans `src/domain.rs`.
- [x] Garder les champs inconnus JSON avec `serde(flatten)` pour ne pas perdre
  des extensions ajoutées par une autre version.
- [x] Fournir des valeurs par défaut pour les champs absents et inférer
  `loop_mode` à partir de `play_mode` dans les anciennes sessions.
- [x] Implémenter les fonctions JSON de chargement/sauvegarde dans
  `src/persistence.rs`.
- [x] Résoudre les répertoires de données Windows (`APPDATA`, replis prévus) et
  les emplacements macOS/Linux dans `src/paths.rs`.
- [x] Implémenter la migration d’un fichier historique sans écraser un fichier
  déjà présent.
- [x] Tester données synthétiques de playlists Python, champs inconnus,
  anciennes versions, valeurs absentes, aller-retour JSON et règles de
  sauvegarde de position.
- [x] Tester lecture/écriture des fichiers temporaires, fichiers absents,
  JSON invalide, écriture atomique, migration et protection contre
  l’écrasement.
- [ ] Ajouter des fixtures anonymisées et exportées par l’application Python
  (session, playlist, configurations), avec provenance/version documentées.
- [x] Tester l’échec du remplacement atomique sans modifier la destination.
- [ ] Tester les permissions du dossier utilisateur sur Windows.
- [ ] Vérifier la compatibilité avec plusieurs vraies versions de schéma
  Python, pas seulement les objets JSON synthétiques existants.
- [x] Relier le chargement de session/playlists au démarrage et la sauvegarde
  de session périodique/à la fermeture sans remplacer un JSON invalide.

**Critère de sortie :** ouvrir, modifier, sauvegarder et rouvrir des fixtures
Python sans perte des champs nécessaires ; aucun fichier utilisateur existant
n’est écrasé par une migration.

## Phase 3 — Moteur audio et DSP

**État : [~] pipeline de lecture et DSP principaux implémentés ; essais codecs
réels, matériel 5.1 et effet vinyle manquants.**

### Décodeur, sortie et commandes

- [x] Décoder avec Symphonia ; features actuellement activées : WAV/PCM, AIFF,
  FLAC, MP3 et OGG/Vorbis.
- [x] Refuser les sources dont le nombre de canaux n’est pas mono, stéréo ou
  5.1, avec erreur explicite.
- [x] Ouvrir la sortie CPAL, sélectionner une sortie six canaux si disponible
  et sinon utiliser la configuration par défaut.
- [x] Séparer décodage/DSP et callback CPAL au moyen d’un thread producteur et
  d’un ring buffer SPSC borné.
- [x] Garder le callback de sortie sans verrou et sans allocation applicative ;
  la progression et les erreurs sont transmises par états atomiques/canaux.
- [x] Implémenter play, pause, reprise, stop, volume, état, position écoulée et
  signal de fin dans `audio.rs` et `player.rs`.
- [x] Tester le mapping des six canaux dans l’ordre
  `FL, FR, C, LFE, SL, SR`, le downmix stéréo et l’arrêt du producteur.
- [x] Tester le décodage WAV synthétique et le rééchantillonnage aux limites de
  paquets.
- [ ] Ajouter des fichiers de test courts pour AIFF, FLAC, MP3 et OGG ; tester
  succès, nombre de canaux et erreurs de codec.
- [ ] Vérifier lecture continue, latence, fin de fichier et changements de
  périphérique sur Windows.
- [ ] Valider la vraie sortie stéréo puis la sortie 5.1 avec des canaux
  identifiables, sur du matériel réellement compatible.

### Traitement audio

- [x] Porter les gains par canal, doublement façade/surround, routage de phase,
  séparation/inversion stéréo, mix mono, centre et filtre passe-bas LFE.
- [x] Implémenter un égaliseur paramétrique peak, les bandes standard et libres,
  la conservation de l’état entre blocs et le headroom en cas de boost.
- [x] Implémenter la rotation orbitale des sources stéréo avec vitesse,
  étalement et conservation des voies centre/LFE.
- [x] Tester les mappings, configurations invalides, effets de phase, filtre,
  égaliseur et rotation sans matériel audio.
- [ ] Implémenter l’effet vinyle (wow/flutter, moteur, craquements et bruit),
  avec traitement à allocations bornées/préallouées.
- [ ] Définir et mesurer les limites de CPU, mémoire, latence et allocations du
  pipeline complet.
- [ ] Tester changements de réglage pendant la lecture et comportement après
  erreur ou déconnexion du périphérique.

**Critère de sortie :** tests représentatifs des formats et DSP passent, et
lecture stéréo puis 5.1 est validée sur Windows avec des périphériques réels.

## Phase 4 — Interface et commandes de lecture

**État : [~] fenêtre et transport audio utilisables ; plusieurs panneaux sont
encore des maquettes et aucune barre de recherche ne parcourt les métadonnées.**

### Interface et ressources

- [x] Créer une fenêtre egui/eframe et reprendre la structure générale Python :
  menu, identité visuelle, zone de piste, visualiseur, progression, transport,
  onglets et barre d’état.
- [x] Copier les ressources d’origine dans `assets/` et `assets/icons/`.
- [x] Référencer les 41 SVG : onglets, recherche, transport, actions playlist,
  humeurs et panneaux.
- [x] Charger le logo PNG et fournir une icône native de fenêtre.
- [x] Reprendre le thème sombre et l’accent SolarSound.
- [x] Corriger les contraintes de mise en page de la pochette, du volume et de
  la carte « Prochain ».
- [ ] Faire une capture et un contrôle visuel après le dernier changement des
  icônes/carte ; comparer à une fenêtre Python de dimensions identiques.
- [ ] Vérifier redimensionnement, densité d’affichage, thème clair/sombre Windows,
  clavier, focus, accessibilité et textes longs.

### Lecture et file de lecture

- [x] Garder le contrôleur audio hors du thread UI et échanger commandes et
  événements par canaux.
- [x] Relier les actions play/pause, stop, piste précédente/suivante et volume.
- [x] Ajouter plusieurs fichiers audio par dialogue et accepter le glisser-déposer
  de chemins de fichiers.
- [x] Ajouter le parcours récursif d’un dossier audio en arrière-plan avec
  progression et annulation.
- [x] Sélectionner une piste, lancer la lecture par double-clic, retirer une
  piste ou vider la file.
- [x] Afficher les erreurs du lecteur et les chemins de dépôt inaccessibles.
- [x] Couvrir navigation, formatage de durée et libellés de lecture par tests
  unitaires d’interface.
- [x] Afficher le temps écoulé et une progression proportionnelle ; montrer la
  durée totale quand le décodeur fournit le nombre d’images audio.
- [x] Permettre le déplacement interactif dans la piste lorsque sa durée est
  connue ; le seek rouvre le décodeur et écarte les échantillons antérieurs à
  la cible. Tests WAV synthétique et canal de commandes, dont seek en pause.
- [ ] Gérer le déplacement pour les formats sans durée annoncée par le décodeur.
- [x] Relier les boutons lecture aléatoire et boucle aux modes Python :
  séquentiel/aléatoire et boucle désactivée/liste/piste. Persister les modes,
  parcourir l’ordre aléatoire sans répétition avant la fin et appliquer la
  boucle automatique à la fin d’une piste.
- [x] Relier le cœur de transport à l’ajout/retrait des favoris ; adopter la
  playlist Python par `is_favorites` ou par son nom historique, comparer les
  chemins de façon insensible à la casse sous Windows et sauvegarder sans
  remplacer l’état en mémoire si l’écriture échoue.
- [x] Relier « Coups de coeur » au remplacement de la file et au lancement des
  pistes disponibles ; signaler le nombre de pistes favorites manquantes.
- [x] Rendre « Mes Playlists » navigable et conserver l’affichage des
  playlists personnalisées.
- [x] Créer, renommer, supprimer avec confirmation, charger et modifier les
  pistes des playlists personnalisées ; sauvegarder chaque changement.
- [x] Créer des dossiers, y déplacer des playlists, replier/déplier les
  dossiers et réordonner les playlists et dossiers ; persister ces opérations.
- [x] Attribuer et persister les humeurs sur les playlists ; activer les boutons
  Triste, Motivation, Focus, Chill, Soirée et Flow pour générer un mix, démarrer
  la lecture et signaler l’absence de pistes.
- [x] Réordonner la file par glisser-déposer ; conserver la sélection et la
  piste en cours de lecture quand leurs indices changent ; persister le nouvel
  ordre dans la session.
- [x] Scanner les dossiers en arrière-plan ; afficher le nombre de dossiers
  parcourus et de pistes trouvées, permettre l’annulation et signaler les
  erreurs de lecture. Tests du parcours récursif, des filtres, de la progression,
  de l’annulation et du canal du worker.
- [ ] Tester le transport de bout en bout avec fichiers audio et périphérique
  réel, y compris chargement, erreur, arrêt et fermeture.

### Panneaux représentés mais non portés

- [ ] Remplacer chaque contrôle désactivé dans les panneaux 5.1, Égaliseur,
  Rotation, Vinyle et Paramètres par un état UI persistant et typé.
- [ ] Relier ces contrôles au moteur par événements/commandes, sans accès direct
  au moteur depuis le thread UI.
- [ ] Ajouter des tests d’interaction UI pour les paramètres qui seront migrés.

**Critère de sortie :** lecture et commandes testées en conditions réelles ;
tous les contrôles présentés comme actifs ont un effet observable.

## Phase 5 — Playlists, bibliothèque et métadonnées

**État : [~] file audio persistante, favoris, édition des playlists, dossiers,
ordre et mixes par humeur reliés ; extraction des métadonnées de base ajoutée,
mais affichage, recherche et gestion de bibliothèque restent à faire.**

- [x] Définir les modèles JSON de playlists personnalisées, dossiers, humeurs,
  favoris et pistes.
- [x] Fournir les helpers de lecture/écriture JSON des playlists.
- [x] Charger les playlists personnalisées Python et afficher leurs noms et
  nombres de pistes dans l’onglet « Mes Playlists ».
- [x] Ajouter une file en mémoire avec sélection et retrait de pistes.
- [x] Restaurer et sauvegarder la file, la sélection, l’onglet et le volume
  Python (curseur 0–125) dans la session.
- [x] Filtrer la file affichée par le texte saisi (nom de fichier uniquement).
- [x] Ajouter/retirer la piste active aux favoris, reconnaître la playlist
  Python historique, persister le changement et lancer la playlist de favoris
  en ignorant les fichiers absents. Tests de création, adoption, retrait,
  comparaison des chemins Windows, unicité d’identifiant et filtrage des
  pistes manquantes.
- [x] Créer, renommer et supprimer les playlists personnalisées ; sélectionner
  et lire une playlist ; ajouter la file actuelle ou retirer des pistes ; sauver
  les changements au format Python. Tests des validations, des doublons de
  chemins, des fichiers absents et de la protection des favoris.
- [x] Créer/renommer/supprimer des dossiers ; conserver les playlists à la
  racine lors d’une suppression ; déplacer une playlist entre dossiers ; plier
  les dossiers et réordonner dossiers/playlists. Tests des ordres par scope et
  de la conservation des playlists.
- [x] Associer les six humeurs autorisées aux playlists, conserver les tags
  inconnus importés, sélectionner les pistes des mixes Flow et ordonner les
  pistes avec BPM selon les scores de transition Python ; placer ensuite les
  pistes sans BPM. Tests de validation, de conservation et d’ordre.
- [x] Exporter la bibliothèque complète (playlists et dossiers) en JSON
  compatible Python par une sauvegarde choisie par l’utilisateur ; demander si
  le chargement d’une playlist remplace ou complète la file. Le remplacement
  lance la lecture, l’ajout conserve la file et n’interrompt pas la lecture ;
  les pistes indisponibles sont signalées. Test de conservation de l’ordre lors
  de l’ajout. La version Python n’a pas d’import JSON de bibliothèque.
- [~] Restreindre l’ajout et le scan aux formats audio activés dans Symphonia
  (WAV/PCM, AIFF, FLAC, MP3, OGG/Vorbis), distinguer les fichiers vidéo
  reconnus par la référence Python et les refuser avant la file/décodeur audio ;
  étiqueter les vidéos déjà présentes dans une ancienne file et les omettre au
  chargement des playlists. Les autres formats audio Python et l’import/lecture
  vidéo restent à traiter avec les codecs et le moteur vidéo.
- [x] Ajouter `lofty` 0.21.1 (licence MIT OR Apache-2.0) pour lire titre,
  artiste, album, genre, durée, BPM et pochette intégrée ; utiliser le nom de
  fichier si le titre manque, des champs vides/optionnels si les tags manquent,
  et les pochettes voisines `cover`/`front` comme repli. La version 0.25.5
  exige Rust 1.89, au-dessus du `rust-version` 1.81 du projet ; 0.21.1 est
  épinglée. Les erreurs de lecture sont remontées. Tests WAV synthétiques des
  tags, BPM invalides, durée, pochette intégrée/voisine et fichier corrompu.
- [x] Afficher titre, artiste, album et durée disponibles dans la file et le
  panneau « Prochain » ; afficher un titre de repli pendant le chargement,
  charger les tags en arrière-plan et signaler dans la ligne les erreurs de
  lecture des métadonnées. Le lecteur principal affiche également les tags du
  morceau actif.
- [x] Afficher les pochettes intégrées/voisines dans le lecteur et l’aperçu
  « Prochain », avec l’icône SVG de repli si aucune image valide n’est
  disponible. Décoder et réduire les images en arrière-plan, limiter leur taille
  d’entrée et signaler les erreurs au survol des pochettes de repli. Tests de
  décodage PNG, dimensions du rendu et données invalides.
- [x] Implémenter recherche par piste, album, artiste et playlist, avec
  résultats sélectionnables : lecture de la piste/collection ou ouverture de
  la playlist. La recherche couvre la file, les playlists personnalisées et
  les pistes indexées dans les dossiers de bibliothèque.
- [x] Scanner les dossiers de bibliothèque configurés en arrière-plan, lire les
  métadonnées, afficher la progression, permettre l’annulation et signaler les
  erreurs ainsi que les chemins rencontrés plusieurs fois.
- [ ] Ajouter index/cache, tri et rafraîchissement de bibliothèque après
  changement de fichier.
- [ ] Détecter les pistes déplacées/renommées et proposer la résolution des
  chemins manquants sans supprimer silencieusement les entrées.
- [ ] Tester les résultats et formats en les comparant au comportement Python.

**Critère de sortie :** playlists persistantes et bibliothèque retrouvées après
redémarrage ; recherche et métadonnées concordent avec les cas de référence.

## Phase 6 — Réglages et fonctions système

**État : [~] chargement et sauvegarde de session reliés ; réglages DSP et
fonctions système ne sont pas encore portés.**

- [x] Représenter dans la session les réglages existants : langue, volume,
  périphérique, spatialisation, EQ, normalisation, vinyle, raccourcis, couleurs,
  polices, démarrage et restauration de position.
- [x] Définir les chemins utilisateurs selon la plateforme et copier un fichier
  historique sans écrasement.
- [x] Tester valeurs par défaut, anciennes versions et règles de sauvegarde
  de la position dans le modèle.
- [x] Charger session et playlists au démarrage ; signaler les erreurs et
  empêcher l’écrasement des données corrompues.
- [x] Sauvegarder les changements de session et la position par intervalle,
  puis à la fermeture, avec remplacement atomique du JSON.
- [x] Restaurer dimensions/position/état maximisé de fenêtre, onglet, file,
  sélection de piste et volume sans lancer automatiquement la lecture.
- [x] Reprendre la position audio enregistrée selon
  `resume_position_on_startup`, uniquement au premier clic explicite sur
  Lecture après le démarrage ; aucune lecture automatique. Les positions
  invalides sont signalées et ignorées.
- [ ] Relier les panneaux de réglages à CPAL/DSP et persister chaque changement.
- [ ] Migrer thèmes, presets de couleur, polices, langue et raccourcis clavier.
- [ ] Tester `APPDATA`, replis Windows, permissions et fermeture forcée ; les
  chargements absents/invalides et la sauvegarde normale sont déjà couverts sur
  répertoires temporaires.
- [ ] Lire les arguments de lancement et ouvrir les fichiers demandés au
  démarrage.
- [ ] Implémenter sous Windows l’instance unique et le relais sécurisé des
  chemins transmis par les instances suivantes.
- [ ] Adapter l’association de fichiers et le lancement au démarrage seulement
  si leur intégration à l’installeur Python le confirme.

**Critère de sortie :** une installation existante peut être migrée, utilisée,
fermée et relancée sans perte de session ni écrasement de données.

## Phase 7 — Vidéo

**État : [ ] non commencée côté moteur ; l’onglet actuel est une maquette.**

- [ ] Inventorier les formats/containers, sous-titres, commandes et cas d’usage
  pris en charge par la version Python.
- [ ] Évaluer FFmpeg et GStreamer pour compatibilité Windows, redistribution,
  licences, taille du paquet et codecs ; consigner le choix avant ajout des
  dépendances.
- [ ] Implémenter démultiplexage et décodage vidéo hors thread UI.
- [ ] Choisir le rendu vidéo compatible avec egui/eframe et la cible Windows ;
  valider les surfaces GPU et le chemin de repli.
- [ ] Ajouter lecture, pause, seek, durée, vitesse, plein écran, image suivante/
  précédente et sous-titres selon le périmètre Python.
- [ ] Synchroniser audio/vidéo, réutiliser le pipeline audio si possible et
  définir le comportement de resynchronisation.
- [ ] Gérer formats/codecs indisponibles, erreur de décodage, fichier tronqué et
  périphérique audio indisponible avec erreurs visibles.
- [ ] Tester un jeu représentatif de codecs et containers sur Windows, avec
  mesures de synchronisation et de ressources.

**Critère de sortie :** lecture vidéo validée sur les formats cibles, contrôles
de transport et synchronisation testés, dépendances redistribuables.

## Phase 8 — Parité, packaging et bascule

**État : [~] ressources et icône incluses ; matrice de parité, CI et package
Windows restent à créer.**

- [x] Intégrer le logo et les icônes dans le binaire Rust.
- [ ] Construire une matrice de parité basée sur les fonctions visibles,
  documentation et tests Python ; associer à chaque ligne un test ou une
  procédure manuelle reproductible.
- [ ] Vérifier toutes les phases bloquantes, y compris audio 5.1 réel, vidéo,
  persistance, bibliothèque et contrôles UI ; documenter les exceptions
  acceptées.
- [ ] Ajouter workflows CI pour `cargo fmt --check`, Clippy, tests et build
  Windows reproductible.
- [ ] Choisir un système de packaging Windows cohérent avec l’application
  Python (portable et/ou installateur) et inclure les licences/attributions.
- [ ] Ajouter icône au binaire/installeur, ressources embarquées, version,
  désinstallation, raccourcis, associations de fichiers si retenues.
- [ ] Tester installation propre, mise à niveau, lancement portable,
  désinstallation et préservation des données utilisateur.
- [ ] Comparer les résultats et performances au build Python sur un jeu de
  scénarios réel.
- [ ] Ne déclarer la migration complète qu’après validation de tous les critères
  de parité convenus et des tests d’installation Windows.

## Ordre conseillé pour la reprise

1. Terminer l’interface audio : durées inconnues, états actifs des boutons,
   ordre de file et intégration des configurations DSP déjà présentes dans le
   moteur.
2. Ajouter fixtures anonymisées exportées par Python, puis tests de formats
   audio supplémentaires et validation sur matériel réel, notamment 5.1.
3. Porter édition de playlists, métadonnées et bibliothèque avec scan en
   arrière-plan.
4. Valider les choix vidéo, puis implémenter et tester le pipeline vidéo.
5. Fermer les écarts de fonctions système, puis établir matrice de parité, CI et
   packaging Windows.

## Risques et limites à garder visibles

- Le moteur audio contient une rotation orbitale, mais pas encore l’effet
  vinyle ; aucune validation matérielle CPAL/5.1 n’est enregistrée.
- Les contrôles DSP et les panneaux des captures sont encore en grande partie
  visuels/désactivés. La ressemblance des panneaux ne vaut pas migration de leur
  comportement.
- La progression de lecture affiche le temps écoulé et parfois la durée totale ;
  le seek est actif uniquement quand la durée est connue. La file, sa sélection,
  l’onglet et la position sont sauvegardés/restaurés. La lecture ne redémarre
  pas automatiquement ; la reprise positionnelle requiert un clic explicite
  sur Lecture et le réglage `resume_position_on_startup`.
- Les playlists personnalisées prennent en charge la création, le renommage,
  la suppression confirmée, le chargement, l’ajout de la file et le retrait de
  pistes. Les dossiers, déplacements, ordres et humeurs sont persistés ; les
  modes d’affichage arbre/détails restent à relier.
- L’onglet vidéo est un placeholder ; il n’y a pas de décodeur vidéo.
- Les tests de compatibilité JSON actuels sont synthétiques. Aucun fichier
  personnel Python n’a été utilisé.
- Les tests Rust ne remplacent pas les tests PyQt/Python ; les résultats
  fonctionnels doivent être comparés au comportement de référence.
- La sortie 5.1 réelle et la vidéo restent les principaux risques techniques.
- La version Python doit rester intacte. Des changements Python préexistants
  signalés dans `audio/engine.py`, certains tests audio et `__pycache__` ne font
  pas partie de cette migration.
