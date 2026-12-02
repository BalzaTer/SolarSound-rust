# SolarSound Rust

Nouvelle application native Rust, développée à côté de la version Python pour
permettre une migration progressive sans interrompre l’application existante.

## Pré-requis

- Rust stable via rustup (Cargo inclus)
- Une cible de bureau prise en charge par `eframe`

## Développement

```powershell
cargo run
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
```

L’interface native egui reprend la composition de la fenêtre Python : barre de
menus et recherche, identité visuelle, zone de piste et visualiseur solaire,
progression, transport et onglets Playlist, Vidéo, Mes Playlists, 5.1,
Égaliseur, Rotation, Vinyle et Paramètres. Les 41 icônes SVG d’origine sont
rendues avec `egui_extras` dans les onglets, les commandes, les actions de
playlist, la recherche et les humeurs. Les ressources d’origine sont
conservées dans `assets/icons/` ; les logos PNG et l’icône Windows sont aussi
copiés dans `assets/`.

La lecture audio et l’onglet Playlist sont reliés au lecteur Rust : ajout par
dialogue ou glisser-déposer, sélection, navigation, lecture/pause, arrêt et
volume. Le scan récursif des dossiers s’exécute en arrière-plan, affiche le
nombre de dossiers et de pistes parcourus, et peut être annulé. Les pistes de
la file peuvent être réordonnées par glisser-déposer ; la sélection et la piste
en cours restent associées au bon morceau, et le nouvel ordre est sauvegardé
dans la session. Les formats audio acceptés sont ceux activés dans Symphonia
(WAV/PCM, AIFF, FLAC, MP3 et OGG/Vorbis). Les extensions vidéo de la version
Python sont reconnues, mais écartées de la file audio ; leur import et leur
lecture attendent un moteur vidéo dédié. Lors de l’ajout aux playlists ou aux
favoris, `lofty` extrait titre, artiste, album, genre, durée et BPM ; un titre
absent reprend le nom du fichier, les autres tags absents restent vides ou
optionnels. La pochette est lue depuis les tags ou, à défaut, depuis une image
voisine `cover`/`front`. Le titre, l’artiste, l’album et la durée sont affichés
dans la file, le panneau « Prochain » et le lecteur principal ; leur extraction
se fait en arrière-plan pour préserver la réactivité de l’interface. L’affichage
des pochettes intégrées ou voisines est relié au lecteur et au panneau
« Prochain » ; une icône SVG sert de repli quand l’image manque ou est illisible.
Le décodage et la réduction des images sont effectués en arrière-plan.
La recherche globale regroupe les résultats par piste, album, artiste et
playlist ; sélectionner une piste la joue, sélectionner un album ou un artiste
charge sa collection, et sélectionner une playlist ouvre son panneau. Elle
recherche parmi les pistes de la file, des playlists personnalisées et des
dossiers de bibliothèque configurés. Le filtre local de la file reste séparé.
Les dossiers peuvent être ajoutés dans la section Bibliothèque des Paramètres ; leur
indexation des métadonnées s’effectue en arrière-plan avec progression,
annulation, signalement des erreurs et déduplication des chemins.
La session est chargée au
démarrage puis sauvegardée périodiquement et à la fermeture : taille/position
de fenêtre, onglet, file, sélection et volume au format du curseur Python
(0–125). La lecture ne démarre pas automatiquement ;
si `resume_position_on_startup` est activé, la position sauvegardée est reprise
au premier clic explicite sur Lecture. La barre indique le temps écoulé et,
lorsque le décodeur fournit la durée, la progression est interactive et permet
le seek en lecture comme en pause. Les positions invalides sont signalées ; les
formats dont la durée est inconnue n’offrent pas encore le seek. Le cœur du
transport ajoute ou retire la piste active des favoris et indique son état ;
les changements sont sauvegardés au format Python. « Coups de coeur » remplace
la file par les pistes favorites disponibles et lance la lecture, en signalant
les fichiers absents. La playlist historique est reconnue par `is_favorites`
ou par son nom « Mes coups de coeur ». « Mes Playlists » ouvre l’onglet des
playlists personnalisées : création, renommage, suppression confirmée,
chargement avec choix entre remplacement ou ajout à la file, ajout de la file
actuelle et retrait de pistes sont persistés. Le remplacement lance la lecture ;
l’ajout conserve la file et la lecture en cours. Une sauvegarde de toutes les
playlists et dossiers peut être exportée en JSON compatible Python. La version
Python ne fournit pas d’import JSON de bibliothèque. Les favoris sont protégés
des modifications directes. Les dossiers,
le déplacement des playlists entre dossiers, leur ordre et l’état plié/déplié
des dossiers sont également sauvegardés. Les six humeurs se choisissent sur
chaque playlist ; les boutons correspondants génèrent un mix en utilisant les
tags et l’ordre de transition BPM/énergie/tonalité/genre, puis lancent la
lecture. Les pistes sans BPM sont ajoutées à la fin. Les écritures JSON sont
atomiques ; les fichiers invalides ou dont la migration échoue sont signalés et
ne sont pas remplacés. Les autres
onglets reproduisent les panneaux
et contrôles visuels de référence, mais leurs réglages ne sont pas encore reliés
aux moteurs. Les commandes et événements du lecteur passent par des canaux vers
un thread audio dédié ; le thread de l’interface ne contrôle pas directement
CPAL ou le décodeur. Les erreurs sont affichées dans la fenêtre.

Les contrôles de boucle et d’ordre de lecture sont actifs : séquentiel ou
aléatoire, boucle désactivée, boucle de liste ou répétition du morceau. Ces
modes sont sauvegardés avec la session ; l’ordre aléatoire parcourt chaque
morceau une fois avant la fin ; la boucle de liste recommence le parcours et
la boucle de piste répète le morceau courant.

Le modèle de session et de playlists prend en charge les formats JSON utilisés
par la version Python, conserve les champs inconnus lors d’un aller-retour et
fournit les fonctions de chemin et de migration vers le dossier de données
utilisateur. La migration copie les anciens fichiers sans écraser une
destination existante et laisse les sources intactes. La compatibilité et les
écritures sont testées avec des données synthétiques et des répertoires
temporaires ; les fichiers personnels de l’installation Python ne sont ni
copiés ni modifiés pendant les tests.

Le moteur audio décode les WAV PCM, AIFF, FLAC, MP3 et OGG/Vorbis en mono,
stéréo ou 5.1. Il rééchantillonne vers la fréquence du périphérique, choisit une
sortie six canaux lorsqu’elle est disponible et fournit lecture, pause, reprise,
arrêt et volume. Le mapping 5.1 suit l’ordre FL, FR, C, LFE, SL, SR ; sur une
sortie stéréo, les sources 5.1 sont réduites en stéréo. Le callback CPAL ne fait
ni allocation ni verrouillage. Le décodage, le rééchantillonnage et le
traitement DSP s’exécutent dans un thread séparé et alimentent un tampon SPSC
borné. Le traitement spatial porte les gains par canal, les modes double-front
et phase, la séparation/inversion stéréo, le mix mono, le centre et le filtre
passe-bas LFE. L’égaliseur paramétrique peak est également disponible dans ce
thread : bandes standard ou fréquences libres, état conservé entre paquets et
réduction automatique du headroom en cas de boost. L’égaliseur et la rotation
exposent leurs configurations au moteur mais ne sont pas encore reliés à des
contrôles visibles.
La rotation orbitale fait tourner progressivement les sources gauche et droite
sur l’anneau FL/FR/SR/SL ; la vitesse et l’étalement sont configurables, tandis
que le centre et le LFE restent indépendants. L’effet vinyle et les essais sur
un périphérique audio réel restent à faire. Opus n’est pas encore activé.

Les dépendances retenues comprennent CPAL (Apache-2.0) pour la sortie audio,
Symphonia (MPL-2.0) pour le décodage et rfd pour le dialogue natif de sélection
de fichiers. Le packaging devra inclure les notices des dépendances tierces.
