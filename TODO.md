# À faire ensuite

À vérifier en premier, sur le vrai écran (144 Hz) :

- [ ] Link ne saute plus dans Minish Cap avec Fluidité++ (corrigé le 23/12/2026).
- [ ] « FPS écran » proche de 144, en SDL2 et en Vulkan.
- [ ] L'eau glisse d'un bloc ; souris (ajoutée le 23/12/2026).
- [ ] Rendu 3D : fluidité à 144 Hz, force des ombres et du relief (prototype du 23/12/2026).
- [ ] Les fleurs bougent sans à-coups, aucun texte abîmé en combat (corrigé le 23/12/2026).
- [ ] Le glitch au bord de l'écran d'origine a disparu en écran large.

Ensuite :

Fait : manettes, écrans larges (16:9 à 32:9), ajout d'images, horloge réglable, rendu Vulkan, lanceur.

- [ ] **Rendu 3D.** Éditeur en jeu : cliquer sur un dessin et choisir sol, mur, arbre ou eau, gardé dans un fichier par
      jeu. Il réglera ce que le programme devine mal (ombre d'un tapis, lit de Minish Cap).
      Ensuite : combats, ombre des karts.
- [ ] **Écrans larges, jeu par jeu** (`src/field.rs`). Faits : Pokémon de 3e génération, Minish Cap (Europe).
      Personnages dans les marges : Rouge Feu, Émeraude et Saphir 1.1 (France), à compléter dans `CASTS` pour les autres
      versions. Ceux que le jeu n'a pas encore réveillés restent immobiles, et un personnage qui marchait revient à sa
      place de départ quand le jeu l'endort (3 cases au-delà de l'écran d'origine).
- [ ] **Lissage.** Restent par étapes : l'aiguille d'horloge presque horizontale, la pixellisation et le quadrillage des
      entrées en combat, les dessins de plus de 32x32, les tuiles animées de 256 couleurs. La génération d'images (`src/flow.rs`) laisse sans mouvement ce
      qu'elle ne reconnaît pas.
- [ ] **Windows** (demandé le 24/12/2026) : les jeux, `recomp` et le lanceur. `cargo check --target x86_64-pc-windows-gnu`
      ne trouve qu'une erreur dans la bibliothèque (la suite n'est pas vérifiée) : `localtime_r` (`src/cart.rs`), qui est
      `localtime_s` sous Windows, arguments inversés. À prévoir aussi :
      1. `recomp` : cible au choix (Windows depuis Linux), nom en `.exe`, chemins `\\?\` de `canonicalize` ;
      2. SDL2 : la lier dans l'exécutable ou poser `SDL2.dll` à côté ;
      3. choix du dossier des sauvegardes (`src/settings.rs`) : `kdialog` et `zenity` n'existent pas là-bas ;
      4. compiler un jeu sous Windows demande Rust et un éditeur de liens : le lanceur doit le dire s'ils manquent ;
      5. essais : `wine` pour démarrer, puis un vrai PC pour Vulkan, le son et la manette.
      Le lanceur et le multijoueur s'écrivent dès le départ sans rien de propre à Linux (liaison par TCP local, pas de
      socket Unix).
- [ ] **Multijoueur à distance** (choix du 24/12/2026). Uniquement à distance, Pokémon d'abord, jusqu'à 4
      joueurs (maximum du câble link), toutes les langues ensemble si le jeu le permet.
      1. fait : câble Pokémon qui supporte le délai (`src/link.rs`), échange réussi entre deux Rouge Feu sur le banc d'essai ;
      2. à essayer : combat, 3 et 4 joueurs, Rubis/Saphir/Émeraude entre eux et avec Rouge Feu, joueur qui disparaît ;
      3. fait : tous les autres jeux à câble (`src/group.rs`), chaque PC fait tourner toutes les consoles. Essayé avec Mario
         Kart et Puyo Pop. Restent : « Single-Pak », mode normal 8/32 bits, plus de jeux, deux PC de marques différentes ;
      4. fait : connexion directe par IP et port (`src/net.rs`, onglet Link). À essayer entre deux PC ;
      5. serveur (Rust) et site : joueurs connectés, qui héberge, quel jeu ; on rejoint avec un code ami ; il relaie les
         données pour qu'il n'y ait pas de port à ouvrir. Jamais de ROM envoyée, jamais d'adresse IP affichée.
         Code ami tiré au hasard à chaque connexion, invisible par défaut. Tout en local d'abord, puis sur le serveur de
         l'utilisateur (GitHub Actions peut compiler et déployer, pas héberger) ;
      6. copie de la sauvegarde avant chaque partie, accélération bloquée pendant la liaison.
- [ ] **Cadeaux Pokémon** : fait (24/12/2026) dans le lanceur. Restent : réussir avec Émeraude (la sauvegarde d'essai n'est pas
      assez avancée) et Saphir (pas de sauvegarde) ; le vrai câble de `src/gift.rs` n'a que le mode à plusieurs consoles.
- [ ] **Traductions** : fait (24/12/2026), `src/text.rs`. Restent : textes compressés (Golden Sun, Zelda) ; allonger les textes
      rangés par distance et non par adresse (Minish Cap) ; aperçu dans le jeu.
- [ ] **Archipelago** (demandé le 24/12/2026) : multiworld randomizer, <https://archipelago.gg>. À étudier : quels jeux GBA il
      gère et pour quelle version de ROM ; se faire passer pour son connecteur BizHawk (lecture et écriture de la mémoire)
      pour garder son client officiel ; chaque partie donne une ROM modifiée, donc à recompiler ou à interpréter.
- [ ] **Patchs.** Essayer *Pas de combat sauvage* en jeu sur Émeraude et Saphir ; patchs pour Sonic et Mario Kart ; liste qui défile (11 au plus).
- [ ] **Souris.** Pas encore compris : la grille de Mario Kart, les listes qui défilent.
- [ ] **Vulkan.** `src/shaders/draw.comp` refait `View` (`src/ppu.rs`), `search.comp` et `flow.comp`
      refont `Flow::new` et `Flow::between` (`src/flow.rs`) : changer les deux ensemble, lancer
      `src/shaders/build.sh`, puis comparer avec `--headless N image.ppm --smooth --vulkan` (0 point de différence).
      Reste, par ordre d'intérêt :
      1. autres cartes et systèmes : seulement essayé sur une AMD sous Linux ; Vulkan 1.3 exigé ;
      2. HDR et écrans à fréquence variable ; choix de la carte quand il y en a plusieurs.

Idées proposées, pas demandées : sauvegardes instantanées, retour en arrière, réglages par jeu, vitesse d'accélération,
captures d'écran, vibration et capteurs, codes de triche.
