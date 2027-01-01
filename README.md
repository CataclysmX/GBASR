# GBASR – recompilateur statique GBA (Rust)

Transforme une ROM de Game Boy Advance en programme natif pour Linux ou Windows, avec écran large, mouvements lissés à la
fréquence de l'écran, rendu 3D à l'essai, patchs, traduction et jeu à distance.

**Aucun jeu ni BIOS n'est fourni**, et aucun lien pour en trouver : il faut ses propres ROM, copiées de ses cartouches.

## Installer

Télécharger l'archive de son système dans les [releases](https://github.com/CataclysmX/GBASR/releases) et l'extraire, ou
cloner ce dépôt. Les jeux sont compilés sur le PC, il faut donc dans les deux cas [Rust](https://rustup.rs), et :

- **Linux** : SDL2 avec ses fichiers de développement (`sdl2-compat` ou `sdl2` sur Arch et Manjaro, `libsdl2-dev` sur Debian
  et Ubuntu). Pour faire des `.exe` : mingw-w64, cmake et `rustup target add x86_64-pc-windows-gnu`. Avec Rust 1.101, celui
  d'Ubuntu 24.04 est trop ancien (les `.exe` plantent au lancement) ; celui de 26.04 convient ;
- **Windows** : [cmake](https://cmake.org/download/) et les outils C++ de Visual Studio, que l'installateur de Rust propose.

Sans Rust, le lanceur prévient à l'ouverture : les jeux déjà compilés marchent, mais pas la compilation, les traductions ni le
serveur de rencontre. Vulkan 1.3 est facultatif. Créer un dossier `roms/` à la racine du projet et y mettre ses fichiers `.gba`. Dans l'archive, les
programmes sont déjà compilés, à la racine : `./launcher` au lieu de `./target/release/launcher`.

    cargo build --release
    ./target/release/launcher                  # fenêtre : choisir un jeu, le compiler si besoin, jouer
    ./target/release/recomp                    # choisir dans la liste des jeux de roms/
    ./target/release/recomp --run "metroid fusion"   # chercher par nom, compiler et lancer
    ./target/release/recomp --run chemin/jeu.gba
    ./target/release/recomp --windows "mario kart"   # un .exe pour Windows, dans le même dossier out/<jeu>/

Le **lanceur** liste les ROM de `roms/` (sous-dossiers compris), les jeux déjà compilés en premier. Taper cherche par nom ;
Entrée, double clic ou A joue, en compilant d'abord s'il le faut ; F5 ou X met le jeu dans la file de compilation. F6 ou Y
(deux fois) y met tous ceux de la liste qui ne sont pas prêts : chercher d'abord pour n'en prendre qu'une partie. Suppr en
retire un, F8 la vide. Elle attend la fin d'une partie en cours, et s'arrête sous 5 Go libres. « ancien » : `src/` a changé depuis la
compilation, le jeu marche quand même. En cas d'échec, voir `out/launcher.log`.

**Cadeaux Pokémon** : choisir une ROM de distribution dans le lanceur, puis le jeu compilé qui le reçoit. La sauvegarde
d'avant est copiée à côté (`….avant-cadeau.sav`). *BUUJ - Top 10 (FRE)* fait choisir
entre dix Pokémon ; *Aura Mew* accepte les jeux français ; *10th Anniversary* veut un jeu
anglais.

**Traduire un jeu** : F7 dans le lanceur (ou `recomp --texts JEU`) écrit ses textes dans `out/<jeu>/textes.po`, un format que
lisent Poedit, les outils de traduction et tout éditeur de texte. Écrire la traduction dans `msgstr`, garder les codes entre
accolades, puis F5 : le jeu est recompilé avec, sans que la ROM change. Refaire F7 garde ce qui est déjà traduit.

- Un texte peut être plus long que l'original, sauf ceux marqués « octets au plus » (noms en liste, ou jeux comme Minish Cap).
  Le jeu ne coupe pas les lignes lui-même : garder à peu près leur longueur.
- Ce qui n'a pas pu être mis est dans `out/<jeu>/textes-problemes.txt`. Les lettres absentes du jeu sont remplacées par les
  plus proches (é → e) quand c'est possible.
- Marche avec Pokémon (Rubis à Émeraude, sauf japonais) et les jeux qui écrivent en alphabet ordinaire. Pas avec les textes
  compressés ou dessinés. Pour un jeu qui a son propre alphabet, mettre à côté un fichier `table.tbl` en UTF-8 : une ligne par lettre
  (`41=A`, `0A=\n`) et `/00` pour l'octet qui finit un texte.
- Quelques lignes sans aucun sens sont des données prises pour du texte : les laisser vides.

**Jouer à distance** : Échap, onglet **Link**. L'un choisit *Héberger* et donne son **code ami** ; les autres, *Rejoindre* puis ce
code. Il faut pour cela le serveur de rencontre, sur cet ordinateur pour le moment :
touche F9 du lanceur, qui l'arrête en se fermant (ou `cd server && cargo run --release`). Sa page <http://127.0.0.1:47421/> montre les joueurs connectés, qui héberge et à quel jeu.
- Le code change à chaque connexion. On n'apparaît sur la page qu'avec *Visible* sur oui (non par défaut), sous le *Pseudo*
  choisi. Un hôte visible y montre son code : tout le monde peut le rejoindre. Aucune adresse IP n'est affichée.
- Serveur ailleurs : le lancer avec `cargo run --release -- 0.0.0.0:47421`, et mettre `SERVER=son.adresse:47421` dans les
  paramètres de chaque joueur. `SERVER=` vide : jamais de serveur.
- Sans serveur : donner son adresse au lieu du code. Par Internet, l'hôte doit alors ouvrir le port TCP 47420 sur sa box et
  donner son adresse publique.

La sauvegarde d'avant la dernière connexion est dans `….avant-link.sav`. Pas d'accélération pendant que le jeu se sert du câble. Tout est chiffré, avec le serveur
et de joueur à joueur : le serveur relaie sans pouvoir lire en passant. Le jeu retient la clé du serveur (`SERVER_KEY` des
paramètres) et refuse un serveur qui en a changé ; s'il a vraiment été réinstallé, effacer cette ligne, ou remettre l'ancien
fichier `~/.local/share/gbasr-server/key`. En connexion directe par adresse, personne ne peut écouter, mais rien ne prouve qui
répond : n'héberger que pour des gens de confiance. Au lancement du jeu : `--host`, `--join CODE` ou `--join ADRESSE`.

- *Pokémon Rubis, Saphir, Rouge Feu, Vert Feuille, Émeraude* : chacun joue de son côté, puis va au Club Link à l'étage d'un
  Centre Pokémon ; l'hôte confirme.
- *Les autres jeux qui ont un mode câble* (« Multi-Pak », une cartouche par joueur), jusqu'à 4 : quand tous sont connectés,
  l'hôte choisit *Partie : lancer*, et le jeu redémarre pour tous. Il faut la même version de GBASR partout, et chacun doit
  avoir dans `roms/` les jeux de tous les joueurs (rien à faire si c'est le même). Les sauvegardes sont envoyées aux autres
  joueurs. Les touches ont quelques images de retard, selon la connexion ; les patchs sont coupés pendant la partie. Le mode à
  une seule cartouche (« Single-Pak ») et l'adaptateur sans fil ne marchent pas.

`recomp` traduit le code ARM/Thumb de la ROM en Rust, puis le compile avec le runtime (`src/`). Chaque jeu a son
dossier et son exécutable : `out/<nom du jeu>/<nom du jeu>`. Les fichiers de compilation
sont supprimés à la fin. Il est autonome, ROM incluse (ne pas le distribuer) : on
peut le copier seul sur un autre PC Linux qui a SDL2.

- En jeu, **Échap** (Guide ou clic du stick gauche à la manette) ouvre les paramètres, communs à tous les jeux et
  rangés par onglets : Image, FPS, Son, Jeu, Patchs, Touches (Gauche/Droite sur la barre du haut, Tab, L1/R1, ou la souris).
  - **Écran** : 3:2, 16:9, 21:9, 31:9, 32:9 ou forme de la fenêtre. Les marges prolongent les décors quand le jeu
    le permet, sinon elles affichent un halo. Les Pokémon de 3e génération et Minish Cap (Europe) y dessinent leur
    vraie carte. Rouge Feu, Émeraude et Saphir 1.1 (France) y montrent aussi les personnages ;
  - **Couleurs** : vives, ou comme sur l'écran de la GBA. **Filtre** : contours lissés, grille LCD, ou
    *flou GBA* (les pixels se fondent un peu entre eux, comme sur la vraie dalle ; à combiner avec *écran GBA*) ;
  - **Rémanence** : l'ancienne image s'efface en douceur, comme sur la dalle lente de la GBA. Ce qui clignote pour paraître
    transparent le devient ; en échange, les mouvements laissent une légère traînée ;
  - **Rendu** : *SDL2*, l'image est dessinée par le processeur ; ou *Vulkan*, par la carte graphique, à la finesse de
    la fenêtre (Vulkan 1.3 ; retour à SDL2 en cas de problème) ;
    *3D (essai)* garde l'image et la caméra du jeu, et l'éclaire : ombres courtes, toutes dans le même sens, et volumes
    arrondis (vue de dessus : Pokémon, Zelda). Vue de côté (Sonic) : sol en épaisseur. Piste (Mario
    Kart) : sol net sur toute la largeur. Ce qui est debout vient de la carte du jeu
    (Pokémon, Minish Cap) ; il est deviné dans les autres, avec des erreurs. Menus plein écran, combats et jeux
    déjà en 3D gardent l'image normale. Pas d'images générées dans ce mode. L'eau reflète
    les arbres et les maisons au bord ;
  - **Nuages** : leur ombre passe sur le sol, en extérieur. Avec le rendu *3D*, ou *Vulkan* et *Fluidité* ou *Fluidité+* ;
  - **Lissage** : dessine les mouvements à la fréquence de l'écran (144 Hz par exemple), plus finement qu'un pixel GBA.
    Les fondus, les volets des transitions et les animations des petits personnages (jusqu'à 32x32) sont lissés aussi.
    *Fluidité* : 1 image de retard (17 ms), pour les jeux déjà à 60 images/s. *Fluidité+* : lisse aussi les jeux à
    30 et 20 images/s, 3 images de retard (50 ms). *Fluidité++* : génère en plus des images pour les jeux qui
    redessinent tout l'écran (3D, vidéos), 4 images de retard (67 ms), avec parfois des défauts autour des objets ;
  - **Infos (FPS)** : temps de dessin (et de la carte graphique avec Vulkan), images/s de l'écran, du jeu (et sa vitesse), images différentes par seconde (Animation).
  - **Heure** (Émeraude, Saphir, Rubis…) : *réelle* ; *réelle x2*, qui part de l'heure du lancement et avance deux fois
    plus vite ; ou *manuelle*, à régler, qui avance ensuite normalement, même jeu fermé ;
  - **Patchs** : ceux du jeu lancé, tous éteints au départ, et le choix est gardé pour chaque jeu. Fournis :
    - Pokémon Rubis, Saphir, Émeraude, Rouge Feu, Vert Feuille, et les jeux faits à partir d'eux si leur code est resté le même
      (Psychic Adventures) : *Multi Exp* (ceux qui n'ont pas combattu gagnent la moitié, sans message), *Expérience x2* et
      *x4* (les deux ensemble : x8), *Combats rapides* (le jeu avance 4 fois plus vite en combat, la musique reste normale),
      *Exploration rapide* (2 fois plus vite hors combat), *Transitions rapides* (fondus, portes, entrée en combat : 4 fois).
      Les trois derniers s'arrêtent pendant un échange ou un combat à distance ;
    - *Pas de combat sauvage* (Rouge Feu, Émeraude, Saphir, Psychic Adventures), *Courir partout* (les mêmes sauf Saphir ; il
      faut les chaussures de sport), *Coeurs infinis* (Minish Cap).

    Pour en ajouter, créer `patchs.txt` à côté du jeu, puis le relancer :

        [Nom du patch]
        32002AEA 0018
        - 32002AEA 0008

    Ce sont des codes CodeBreaker non chiffrés (types 2, 3, 6, 7, 8, A), pour la bonne version du jeu. La ligne avec `-`, facultative,
    est écrite quand on éteint le patch. Les patchs qui changent la ROM (IPS, BPS, type 5) ne marchent pas : le code est déjà compilé ;
  - **Souris** (onglet Jeu) : un clic choisit une ligne de menu ou passe un texte, clic droit = B, molette = haut/bas. Marche avec les menus à
    curseur ; dans les menus très animés (grille de Mario Kart) ou qui défilent, le clic peut ne rien faire. Pendant un fondu, il attend ;
  - **Touches** : clavier et manette (branchement à chaud, le stick gauche sert de croix).
- La sauvegarde (`.sav`, même format que mGBA) est à côté de l'exécutable, dans `out/<jeu>/` : la recompilation la garde,
  mais supprimer ce dossier la supprime. S'il n'y en a pas, celle qui est à côté de la ROM y est copiée. Pour un dossier
  commun à tous les jeux : *Jeu* > *Sauvegardes* (Entrée pour choisir, avec kdialog ou zenity ; flèches pour revenir au
  défaut), ou `SAVES=` dans les paramètres. Seule la sauvegarde du jeu en cours suit le changement ; un autre fichier déjà
  présent est renommé en `.old.sav`. `--save FICHIER` pour une seule partie.
- **Copies de sauvegarde** : à chaque lancement, et au plus toutes les 10 minutes quand le jeu sauvegarde, celle d'avant est copiée dans
  `copies/<jeu>/`, à côté du `.sav`. Les 10 dernières sont gardées, puis une par jour sur 20 jours. Pour revenir en arrière :
  *Jeu* > *Restaurer*, choisir la date, Entrée ; le jeu redémarre, et la sauvegarde remplacée est copiée avant.
- Aucun BIOS n'est utilisé ni fourni : `src/bios.rs` réécrit ses fonctions en Rust. Les ROMs, les jeux compilés (qui
  contiennent la ROM) et les sauvegardes sont exclus par `.gitignore`.
- Le code copié en RAM, ou non découvert, passe par l'interpréteur de secours. Les adresses ROM concernées sont
  notées dans `out/<jeu>/misses.txt` ; relancer `recomp` sur le jeu les compile.
- Tests : `./test.sh` (télécharge les ROMs de jsmolka/gba-tests).
- Paramètres : `~/.local/share/gbasr/settings.txt`. Pour reprendre le développement : `NOTES.md` et `TODO.md`.

Sauvegardes gérées : SRAM, Flash 64K/128K, EEPROM 512 o/8 Ko (détectées dans la ROM), et horloge RTC.
Non géré : adaptateur sans fil, câble à une seule cartouche (« Single-Pak »), capteurs (gyroscope, solaire, vibration), timings
exacts au cycle.

## Licence et mentions légales

Code sous licence [MIT](LICENSE). Elle ne couvre que ce dépôt, pas les jeux.

Projet de fans, sans aucun lien avec Nintendo, Game Freak ou The Pokémon Company, ni approuvé par eux. Game Boy Advance,
Pokémon, Zelda, Mario Kart et les autres noms cités sont des marques de leurs propriétaires ; ils ne servent ici qu'à dire
avec quels jeux le programme marche.

Ce dépôt ne contient ni ROM, ni BIOS, ni image, son ou texte tiré d'un jeu. Un jeu compilé contient sa ROM : **ne pas le
distribuer**, pas plus que le dossier `out/`.
