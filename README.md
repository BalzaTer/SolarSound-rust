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
volume. Les autres onglets reproduisent les panneaux et contrôles visuels de
référence, mais leurs réglages ne sont pas encore reliés aux moteurs. Les
commandes et événements du lecteur passent par des canaux vers un thread audio
dédié ; le thread de l’interface ne contrôle pas directement CPAL ou le
décodeur. Les erreurs sont affichées dans la fenêtre. La file n’est pas encore
persistante et la navigation dans une piste n’est pas encore disponible.

Le modèle de session et de playlists prend en charge les formats JSON utilisés
par la version Python, conserve les champs inconnus lors d’un aller-retour et
fournit les fonctions de chemin et de migration vers le dossier de données
utilisateur. Cette compatibilité est testée avec des données synthétiques ; les
fichiers personnels de l’installation Python ne sont ni copiés ni modifiés
pendant les tests.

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
