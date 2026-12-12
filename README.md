<p align="center"><img src="assets/brand/banner.png" alt="Sillon" width="720"></p>

# Sillon

Ta musique Spotify, accrochée en haut de l'écran Windows : une pilule discrète, teintée par la pochette,
qui s'ouvre au survol. Écrit en Rust avec [Slint](https://slint.dev), sans navigateur embarqué.

> Sillon est un projet indépendant, ni affilié à Spotify ni approuvé par Spotify.

## Installer

1. Télécharge `sillon.exe` depuis la [dernière release](https://github.com/Convicts42/sillon/releases/latest).
2. Lance-le. Sillon s'installe dans `%LOCALAPPDATA%\Programs\Sillon` (sans droits administrateur),
   s'ajoute au démarrage de Windows et apparaît dans **Paramètres › Applications installées**.

L'exécutable n'est pas signé : Windows SmartScreen peut afficher « Windows a protégé votre ordinateur ».
Clique sur **Informations complémentaires › Exécuter quand même**. Chaque release publie l'empreinte
SHA-256 de l'exe (`sillon.exe.sha256`).

Les mises à jour arrivent seules : Sillon vérifie les releases GitHub toutes les 6 heures, contrôle
l'empreinte SHA-256 du fichier, puis remplace l'exe quand le panneau est fermé. Elles se désactivent dans
les réglages.

Pour désinstaller : **Paramètres › Applications installées › Sillon › Désinstaller**.

## Utiliser

| Geste | Effet |
| --- | --- |
| Survol de la pilule | ouvre le panneau |
| Clic du milieu | lecture / pause |
| Molette | volume |
| Clic droit | réglages |
| Ctrl + Alt + Espace | recherche (réglages tant que Spotify n'est pas connecté) |
| Épingle | garde le panneau ouvert |

En plein écran (jeu, vidéo), la pilule se réduit à un trait ; elle revient quand la souris touche le
bord haut de l'écran.

### Sans compte

Sillon lit ce que Windows sait de la lecture en cours (contrôles média du système) : titre, artiste,
pochette, progression, lecture / pause, précédent, suivant, aléatoire, répétition et volume de Spotify.

### Avec ton compte Spotify

**Réglages › Connecter Spotify** ouvre la page d'autorisation de Spotify dans ton navigateur
(OAuth PKCE : aucun mot de passe ni secret ne passe par Sillon).

L'app Spotify intégrée à Sillon est au niveau « Personal » de Spotify : elle n'accepte que quelques
comptes ajoutés à la main. Pour te connecter avec n'importe quel compte, utilise ta propre app :

1. Sur le [Dashboard Spotify](https://developer.spotify.com/dashboard), crée une app (gratuit, compte
   Premium requis) : nom et description au choix, Redirect URI `http://127.0.0.1:8898/callback`, API
   **Web API**.
2. Dans Sillon, **Réglages › App Spotify › Modifier**, colle son Client ID et enregistre.
3. Pour d'autres comptes que le tien (5 au maximum), ajoute-les dans **User Management** sur le Dashboard.

Une fois connecté, s'ajoutent :

- les **Titres likés** (le bouton « + » ajoute ou retire le titre) ;
- la **file d'attente** ;
- les **appareils** Spotify Connect, pour basculer la lecture ;
- la **recherche**, avec lecture directe ou ajout à la file.

Les commandes à distance de l'API Spotify (changer d'appareil, lire un résultat) demandent un compte
Premium. Les jetons sont rangés dans `%APPDATA%\Sillon\tokens.json` et ne quittent pas ta machine.

## Charte Spotify

Sillon suit les [règles de design de Spotify](https://developer.spotify.com/documentation/design) :

- le logo ou l'icône Spotify accompagne toujours les titres et pochettes affichés ;
- les pochettes ne sont ni recadrées ni recouvertes (coins de 4 px, 8 px en grand) ;
- un bouton **Ouvrir Spotify** (ou **Obtenir Spotify gratuitement**) renvoie vers l'app ;
- la barre de progression est purement informative ;
- les titres tronqués défilent au survol pour rester lisibles en entier.

## Compiler

Il faut Rust stable (MSVC) sous Windows 10 ou 11.

```powershell
cargo build --release
```

Le Client ID de l'app Spotify est intégré à la compilation : `src/spotify.rs`, ou la variable
d'environnement `SILLON_SPOTIFY_CLIENT_ID`. Une copie lancée depuis `target\` ne s'installe pas et ne se
met pas à jour.

Variables utiles en debug : `SILLON_VIEW=now|queue|devices|search|settings|peek|volume` ouvre une vue au
démarrage, `SILLON_DEMO=1` (ou le nom d'une vue) ouvre et ferme la pilule en boucle, `SILLON_FAKE_CONNECTED=1` affiche
l'interface connectée.

### Publier une version

1. Monte la version dans `Cargo.toml` et ajoute sa section dans `CHANGELOG.md`.
2. `git tag v0.2.0 && git push --tags`.

Le workflow `release.yml` compile sur Windows, publie `sillon.exe` et `sillon.exe.sha256`, avec les notes
reprises du CHANGELOG. Les copies installées la récupèrent d'elles-mêmes.

## Structure

| Fichier | Rôle |
| --- | --- |
| `ui/app.slint` | toute l'interface : pilule, panneau, vues, icône de la zone de notification |
| `src/main.rs` | état de l'app, survol, fenêtre fixe et région cliquable, raccourci global |
| `src/media.rs` | contrôles média de Windows (GSMTC) |
| `src/spotify.rs` | API Web Spotify : OAuth PKCE, likes, file, appareils, recherche |
| `src/audio.rs` | volume de Spotify dans le mélangeur Windows |
| `src/accent.rs` | décodage des pochettes et couleur d'accent |
| `src/install.rs` | installation, démarrage avec Windows, désinstallation, instance unique |
| `src/update.rs` | mises à jour via les releases GitHub |
| `src/win.rs` | appels Win32 (styles, placement, région, plein écran) |
| `tools/make_brand.py` | génère le logo, les icônes et la bannière (`assets/brand`) |
