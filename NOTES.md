# Notes pour reprendre le développement

État au 23/12/2026 : Rouge Feu, Émeraude, Saphir et Minish Cap sont compilés dans `out/` avec la dernière version.
Après un changement dans `src/`, il faut relancer `recomp` sur chaque jeu.

## Où est quoi

| Fichier | Rôle |
|---|---|
| `src/bin/launcher.rs` | Fenêtre qui liste les jeux, appelle `recomp` par `cargo run`, puis lance l'exécutable |
| `src/group.rs` | Câble pour tous les jeux : chaque PC calcule les consoles de tous les joueurs, seules les touches voyagent |
| `src/text.rs` | Textes d'un jeu : recherche dans la ROM, fichier PO, retour dans la ROM avant de compiler |
| `src/net.rs` | Messages du câble par TCP : l'hôte numérote les invités et relaie ; `TCP=1` pour le banc d'essai de `link.rs` |
| `src/gift.rs` | Cadeaux : deux consoles sur un câble exact, BIOS du joueur en attente, multiboot ; banc d'essai : `examples/gift.rs` |
| `server/src/seal.rs` | Chiffrement (Noise, bibliothèque `snow`) : NX avec le serveur, clé retenue par le joueur ; NN entre joueurs, à l'intérieur |
| `src/lobby.rs`, `server/` | Serveur de rencontre : codes amis, page des joueurs, relais. `server/` est à part, sans SDL2 ni Vulkan ; les jeux en prennent `seal.rs` ; messages décrits en tête de `server/src/lib.rs` |
| `src/link.rs` | Câble link à distance pour les Pokémon de 3e génération ; banc d'essai : `examples/link.rs` |
| `src/roms.rs` | Liste de `roms/` et place de chaque jeu dans `out/`, pour `recomp` et le lanceur |
| `src/bin/recomp.rs` | Traduit la ROM en Rust et la compile dans `out/<jeu>/` |
| `src/cpu.rs`, `gba.rs`, `bios.rs`, `apu.rs`, `cart.rs` | Processeur, mémoire, BIOS, son, sauvegardes et horloge |
| `src/ppu.rs` | Dessin d'une ligne par le processeur (`View`), à l'échelle voulue |
| `src/smooth.rs` | Garde 12 images du jeu ; `plan()` décide quoi dessiner entre deux, `moves()` calcule les mouvements |
| `src/flow.rs` | Images inventées (Fluidité++) et dessins intermédiaires des petits sprites (`alike`, `Drawing`) |
| `src/field.rs` | Vraies cartes dans les marges ; `CASTS` : adresses des personnages, par version de jeu |
| `src/halves.rs` | Marges des jeux sans carte connue : moitié de décor restée ancienne (Hypnose), fond de 256 points qui défile |
| `src/vulkan.rs`, `src/shaders/` | Même dessin par la carte graphique, puis filtres et mise à l'échelle |
| `src/screen.rs`, `settings.rs`, `frontend.rs`, `mouse.rs` | Couleurs et filtres ; menu ; fenêtre, boucle de jeu, mode sans fenêtre ; clics dans les jeux |

## À savoir

- **Windows.** Compilé depuis Linux : `recomp --windows` (mingw-w64, cmake, `rustup target add x86_64-pc-windows-gnu`). SDL2 est
  dans le programme ; `.cargo/config.toml` le fait compiler par les outils récents. Tests sous Wine, avec un `WINEPREFIX` à part :
  `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C link-arg=-ladvapi32"
  cargo test --release --lib --target x86_64-pc-windows-gnu`. `SDL_VIDEODRIVER=dummy` n'y ouvre pas de fenêtre.
- **Release.** Envoyer une étiquette `v0.1.0` : `.github/workflows/compiler.yml` teste tout, puis publie les archives. `roms::root()` y
  trouve les sources à côté du programme. Binutils 2.41 (Ubuntu 24.04) et Rust 1.101 : `.exe` qui plante dans
  `lang_start`, même pour un programme vide ; d'où Ubuntu 26.04 pour Windows.
- **Bit 13 de BGxCNT.** Il ne sert à rien pour un fond de texte ; `Halves::control` y note « ce fond continue dans les marges »
  (détail dans son commentaire). Un fond de 256 points ne continue qu'après 16 points de défilement sans réécriture, et
  jamais si un sol (plus de 48 lignes, ou réécrit en défilant) s'arrête au bord : Sonic garde donc le halo.
- **Deux moteurs de dessin.** `ppu.rs` et `draw.comp` doivent donner la même image. Seul le halo des marges peut varier,
  de 2/31 au plus. Les `.spv` sont gardés avec les sources ; `src/shaders/build.sh` (glslc) les refait.
- **Écran rapide.** Au-dessus de 100 Hz, le jeu calcule son image suivante pendant le dessin de l'image affichée
  (`early` dans `play`) : l'un après l'autre, ils dépassaient les 6,9 ms disponibles à 144 Hz.
- **Le jeu reste à 59,73 images/s.** « FPS jeu » oscille donc entre 59 et 60, c'est normal.
- **Bord de l'écran d'origine.** Le jeu n'a pas préparé les tuiles au-delà de son propre défilement : entre deux images,
  `text_line` les prend dans la carte.
- **Personnages en morceaux.** Un personnage est souvent fait de plusieurs sprites, découpés autrement à chaque dessin
  (Link). `Scene::groups` les recolle et `whole()` déplace et transforme l'ensemble ; limite : 48x48 pixels.
- **Sauvegardes.** Elles sont dans `out/<jeu>/` : ne jamais vider ce dossier. `recomp` n'y supprime que `build-tmp`.
- **Textes (`text.rs`).** Un texte trop long va à la fin de la ROM et ses adresses sont changées : une fausse adresse abîmerait
  une image, d'où `address` (lue par du code, ou dans une liste) et la règle des groupes. Après un changement, allonger tous les
  textes d'un jeu et y jouer (fait avec Rouge Feu et Advance Wars 2).
- **Vitesse de compilation.** Le moteur et les bibliothèques compilés sont communs à tous les jeux (`target/games`, 200 Mo,
  effaçable), avec un verrou : un jeu à la fois. Les morceaux traduits ne sont pas optimisés : Rouge Feu se compile en 7 s
  au lieu de 37 (16 s la première fois après un changement de `src/`), pour 5 à 15 % de calcul en plus en jeu. Un jeu trop
  lent : `opt-level = 1` dans `src/bin/recomp.rs` (15 s).
- **EEPROM.** Une écriture prend 6,5 ms (`eeprom_ready`) ; sans ce délai Carrera Power Slide s'arrête au démarrage.
- **Personnages des marges.** Le jeu n'éveille que ceux des blocs `pos.x - 2 ..= pos.x + 17`, `pos.y ..= pos.y + 16`
  (`gSaveBlock1.pos`) ; les autres, et ceux des cartes voisines (`gMapGroups`), viennent des données de la carte. Leur
  numéro n'est unique que dans une carte : toujours comparer avec `who()`.
- **Cartes voisines.** Le jeu n'en copie que 7 blocs ; au-delà, `near()` lit les cartes reliées dans la ROM
  (`gMapGroups`, trouvé par `find_groups()` dans toutes les versions). Sans cela les marges changent d'un coup au passage
  d'une carte à l'autre. Un bloc dont les dessins ne sont pas chargés (autre second jeu de dessins) montre la bordure.
- **Dessins animés du décor** (fleurs, eau). `Loops` (`src/smooth.rs`) n'accepte qu'une vraie boucle : mêmes dessins, même
  rythme, deux tours sans interruption et 8 étapes au moins. Moins strict, un message de combat qui revient passait pour une
  animation et laissait des lettres fantômes. `Smoother::tiles` étale chaque changement sur toute sa durée ; `moved`
  (`src/ppu.rs`) et `text` (`draw.comp`) dessinent, avec un fondu entre couleurs proches.
- **Eau.** D'un dessin au suivant elle semble changer de forme ; sur toute la boucle, elle glisse de (-2, +2). `drift` cherche ce
  mouvement commun. Un même carreau sert au bord et au milieu : c'est au dessin que `mates` écarte les couleurs de la berge.
- **Effets.** `draw.comp` ajoute au-dessus des 16 bits de couleur ce qu'est le point (`about`) ; `enhance` (`show.frag`) s'en sert.
  Le sol sous chaque sprite vient de `shadows` (`src/vulkan.rs`). Essai : `EFFECTS=7` avec `--vulkan` (1 ombres, 2 relief, 4 lumière).
- **Rendu 3D** (`src/stage.rs`). Ne connaît aucun jeu : part de `Scene`. Vue de dessus : l'image reste celle de `draw.comp`,
  avec la caméra du jeu (demandé par l'utilisateur, qui n'a pas voulu de caméra inclinée) ; `relief` (`show.frag`) l'éclaire.
  `terrain` décide ce qui est debout : là où on ne peut pas marcher (`Field.around` : collisions des Pokémon et de Minish Cap),
  sinon il devine (contour, couche devant les sprites, dessins où le personnage a marché). Ombre = le masque décalé vers
  le soleil, 16 pixels au plus : rien ne dépend de ce qui est loin, donc rien ne bouge avec la caméra (demandé : les ombres
  calculées par hauteur « bougeaient sans raison »). Le sol se découpe autour des objets d'après le sol voisin (`bare`).
  Un personnage n'est jamais assombri par le décor : il clignotait. Reflets : ceux du décor
  seulement (demandé), calculés avec le terrain, rangés dans les mots de l'eau de `stand` ; les personnages ont ceux du jeu.
  Le défilement d'un jeu repart de 0 en marchant (256 pixels, 16 dans Minish Cap) : `moved` suit la place sur la carte.
  `stage.frag` dessine les vues de côté et les pistes (caméra retrouvée par régression sur les lignes).
  Nuages : `cloud` (`show.frag`), fixes par rapport au monde et poussés par le vent. Dehors ou non : type de carte des Pokémon
  (`Field::open`), sinon un grand lieu avec de l'herbe (`Memory::open`, gardé jusqu'au prochain lieu).
  Avec `Gba::deep`, `field.rs` lit la carte plus loin. Essai : `--smooth --vulkan --3d` (et `--every`) écrit `SORTIE.3d.ppm`.
- **Copies de sauvegarde** (`src/backup.rs`). Avant d'écrire, l'ancien fichier est copié : il est complet, alors qu'une sauvegarde en cours
  s'écrit en plusieurs fois. Revenir en arrière crée une console neuve (`frontend::restore`).
- **Patchs de Pokémon** (`src/pokemon.rs`). Des crochets : dans la table du code compilé, l'adresse où revient un appel mène
  d'abord à `hook`. Les endroits sont reconnus par leur forme (`places`), pas par version. Vitesse : `CallCallbacks` est rappelé
  plusieurs fois par image, et `Gba::hold` fige écran, son et minuteries pendant les tours ajoutés (un seul tour prend déjà
  100 lignes sur 228). Un fondu attend que ses couleurs soient affichées : `shown` est effacé entre deux tours.
  Un fondu fait par l'écran (mode 2) bascule son bit de fin à chaque tour : pas de tour ajouté quand il est mis, sinon le jeu se
  bloque (Ball, attaques Psy). Les 354 attaques ont été jouées une fois avec le patch dans Psychic Adventures. Essayé en combat : Rouge Feu, Émeraude, Saphir, Psychic Adventures. Essai : `--headless` avec `--patch NOM`.
- **Patchs** (`src/patches.rs`, `src/patches.txt`). Codes en mémoire écrits avant chaque image. La ROM ne change pas : code compilé.
  Pas de combat sauvage = `sWildEncountersDisabled` : essayé en jeu sur Rouge Feu ; Émeraude et Saphir : même code dans la ROM
  seulement. Saphir n'a pas *Courir partout* : adresse de `gMapHeader` à trouver. Essai : `--headless ... --patches`.
- **Souris** (`src/mouse.rs`). Aucune adresse de jeu : appuie, regarde ce qui a bougé, garde la ligne la plus proche du clic, puis A.
  Un fondu remet le suivi à zéro, sinon tout l.écran passe pour animé et le clic valide la ligne courante.
  Essai : `--clicks IMAGE:X:Y`.
- **Fondus.** Un mouvement calculé dans le noir est faux et reste en mémoire : `alike` compare aussi les numéros de couleur.
- **Port link.** Le BIOS laisse RCNT (0x4000134) à 0x8000, au démarrage et après RegisterRamReset ; sans cela Sonic
  Advance se croit relancé depuis un autre mode et ouvre un menu vide.
- **Volets.** Si une ligne saute de plus de 64 pixels, la fenêtre entière reste à 60 images/s, sinon l'aiguille se tord.
- **Crash du 23/12.** `progress()` lisait la position d'une fenêtre éteinte à l'image d'avant. Une position peut être
  inconnue (`None`) à tout moment : ne jamais supposer que `at[now]` existe.

## Tester

    cargo test --release --lib        # tests unitaires
    ./test.sh                         # ROMs de test du processeur
    ROM=jeu.gba cargo run --release --example any -- --headless 7345 image.ppm \
        --width 382 --smooth --vulkan --keys 700:START,800:A

`--vulkan` doit annoncer « 0 points differ ». `--series N` écrit les N dernières images. Largeurs : 240 (3:2), 382 (21:9),
550 (31:9). `--keys` appuie sur des touches aux images données. Un exécutable compilé accepte les mêmes options ; sans
fenêtre, il ne touche pas à la vraie sauvegarde.

Déclencher une entrée en combat dans Rouge Feu (France 1.0), avant l'image 7290 : écrire 0x0203C000 en 0x02039A2C, puis
une tâche dans la case 3 de `gTasks` (0x03004FE0, 40 octets par tâche) : fonction 0x080D0BE1, active, précédente 2,
suivante 255, donnée n° 1 = numéro de la transition (0 à 10) ; et mettre 3 comme suivante de la tâche 2.

Après un crash : `coredumpctl list`, et le message dans `journalctl --user | grep panicked -A1`.

## Câble link

- Les Pokémon envoient des paquets de 9 échanges (somme de contrôle, puis 8 mots) et ignorent un paquet vide. Chaque
  console a donc son propre câble virtuel : paquet arrivé, ou paquet vide. L'hôte assemble les rangées de tous.
- La somme de contrôle rendue au jeu est la sienne : les paquets arrivent en retard, elle ne pourrait pas correspondre.
- Le jeu ferme et rouvre la liaison entre chaque écran, en coupant seulement l'interruption du port (bit 14 de SIOCNT).
- Un appel BIOS long (décompression) laisse passer les interruptions (`Gba.busy`), sinon la liaison casse aux changements de salle.
- Essayé le 24/12/2026 : échange complet entre deux Rouge Feu, avec 0 et 6 images de délai aller. À 20 images, la liaison
  tient mais l'échange n'a pas été mené au bout. Échange complet aussi par TCP sur le même PC. Pas essayé : combat, 3 et
  4 joueurs, versions différentes, deux PC.
- **Les autres jeux (`group.rs`).** Tous les PC doivent calculer la même chose au cycle près : même code (empreinte des
  sources dans `ENGINE` ; y ajouter tout fichier qui change le déroulement), mêmes ROM et sauvegardes, même horloge, patchs
  coupés. Le code compilé et l'interpréteur ne voient pas les interruptions au même moment : compilé pour tous si tous ont le
  même, sinon interprété pour tous. Une empreinte de l'état est comparée chaque seconde ; si elle diffère, la partie s'arrête.
  Quand un joueur part, l'hôte envoie des touches vides à sa place. Essais : `examples/group.rs` (plusieurs PC dans un seul
  programme). Vu marcher : Mario Kart, Puyo Pop. Pas fait : « Single-Pak » (swi 0x25 vers un BIOS en attente, comme
  `gift.rs`), transferts en mode normal 8/32 bits.
- Pokémon : si le joueur 2 part et que le joueur 3 reste, le jeu ne voit plus le 3 : les numéros doivent se suivre.
