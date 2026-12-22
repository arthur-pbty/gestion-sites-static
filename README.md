# Gestion des sites statiques

Serveur Rust (axum/tokio), un seul binaire, qui :

- affiche sur `/` une page de connexion, puis l'administration : une carte par site, avec ses
  visites des 7 derniers jours, son poids et sa dernière modification ;
- crée un site à partir d'un dossier ou d'un `.zip` déposé sur l'accueil, servi aussitôt à `/nom/`
  depuis `data/sites/nom/` ;
- importe des fichiers, des dossiers complets et des `.zip` décompressés automatiquement. Un import
  coupé ou une archive abîmée ne change rien au site ;
- garde 30 jours dans une **corbeille** tout ce qui est supprimé ou remplacé (voir « Corbeille ») ;
- retrouve un fichier par son nom dans tout le site, sans tenir compte des accents ;
- permet de choisir le fichier affiché par défaut à `/nom/` (ex. `index.html`) ;
- permet de renommer un site (son adresse devient `/nouveau-nom/`) ;
- intègre un éditeur : cliquer sur un fichier texte (HTML, CSS, JS, JSON, SVG, MD…) l'ouvre
  pour le modifier directement, avec coloration syntaxique et **aperçu en direct** à côté du
  code (Ctrl+S pour enregistrer, Échap pour fermer). Si la session expire, le texte reste là ;
- permet de télécharger un site entier ou un dossier en `.zip`, ou un fichier seul ;
- sert automatiquement les images PNG/JPEG en **WebP** aux navigateurs compatibles ;
- envoie aux visiteurs le HTML, CSS et JS **minifiés** (option par site, activée par défaut) ;
- affiche pour chaque site les **statistiques de visites** sur 24 h (heure par heure), 7 jours,
  30 jours, 90 jours ou 1 an (semaine par semaine) : visiteurs, pages vues, pages les plus vues,
  sources, pays, appareils, navigateurs et systèmes ;
- affiche une page 404 en français ou en anglais selon le navigateur ;
- reprend le style du portfolio (thème clair, polices DM Sans, DM Mono et Space Grotesk servies
  par l'application), sans framework ni service externe ;
- propose la page de connexion et les pages légales en français et en anglais (voir « Langues »).

## Démarrage

```bash
cargo build --release
./target/release/gestion-sites
```

Au premier lancement, un compte `admin` est créé avec un mot de passe aléatoire
**affiché une seule fois dans la console**. Pour le changer :

```bash
./target/release/gestion-sites reset-password   # puis redémarrer le serveur
```

## Déploiement avec Docker

```bash
cp .env.example .env          # puis adapter
docker compose up -d --build
docker compose logs app       # affiche le mot de passe admin du premier lancement
```

Changer le mot de passe :

```bash
docker compose exec -it app /app/gestion-sites reset-password
docker compose restart app
```

**Production avec HTTPS automatique** (Caddy + Let's Encrypt) : pointez le DNS de votre
domaine vers le serveur, puis dans `.env` : `DOMAIN=sites.mondomaine.fr`, `COOKIE_SECURE=1`,
`TRUST_PROXY=1`, `APP_PORT=127.0.0.1:8080`, et lancez :

```bash
docker compose --profile https up -d --build
```

Les données (compte admin, sites, corbeille, statistiques) sont dans le volume Docker `data`. Sauvegarde :
`docker run --rm -v gestion-sites-static_data:/data -v "$PWD":/b alpine tar czf /b/sauvegarde.tgz -C /data .`

L'image fait ~43 Mo (distroless, sans shell), tourne en utilisateur non-root, système de
fichiers en lecture seule (hors `/data`), sans aucune capability Linux.

## Configuration (variables d'environnement)

| Variable         | Défaut           | Rôle |
|------------------|------------------|------|
| `BIND`           | `127.0.0.1:8080` | Adresse d'écoute |
| `DATA_DIR`       | `./data`         | Données (compte admin, sites, corbeille, statistiques, fichiers temporaires) |
| `COOKIE_SECURE`  | `1`              | Cookie de session uniquement en HTTPS. Mettre `0` pour tester en HTTP sur une IP du réseau local (`localhost` fonctionne avec `1` sous Chrome/Firefox). |
| `TRUST_PROXY`    | `0`              | Mettre `1` derrière un reverse proxy (nginx, Caddy) pour lire l'IP réelle dans `X-Forwarded-For` (anti-bruteforce). |
| `MAX_UPLOAD_MB`  | `1024`           | Taille max d'une requête d'import |
| `MAX_UNZIP_MB`   | `4096`           | Taille max décompressée d'une archive (anti « zip bomb ») |
| `SITE_ISOLATION` | `0`              | Mettre `1` pour isoler les sites (voir sécurité) |
| `TZ`             | fuseau système   | Fuseau des statistiques, ex. `Europe/Paris` |

En production : placez-le derrière un reverse proxy HTTPS, par ex. avec Caddy :

```
monsite.fr {
    reverse_proxy 127.0.0.1:8080
}
```

## Sécurité

- Mot de passe haché en **Argon2id**, comparaison à temps constant (même si l'identifiant est faux).
- **Anti-bruteforce** : 5 échecs en 15 min ⇒ IP bloquée 15 min, même si les essais sont envoyés en même temps ou coupés avant la réponse ; un seul calcul Argon2 à la fois.
- **Sessions côté serveur** : jeton aléatoire 256 bits (seul son SHA-256 est stocké), cookie
  `__Host-sid; HttpOnly; Secure; SameSite=Strict`, expiration après 2 h d'inactivité / 12 h max,
  nouveau jeton à chaque connexion (anti-fixation), déconnexion qui détruit la session.
- **CSRF** : toute action modifiante exige le jeton CSRF de la session dans `X-CSRF-Token`
  et une origine identique (`Origin`, `Sec-Fetch-Site`).
- Toute l'API `/_admin/api/*` exige une session ; sans session, seuls la page de connexion
  et les sites publics sont accessibles.
- **Chemins** : `..`, chemins absolus et caractères de contrôle refusés partout ;
  zip : protection « zip slip », liens symboliques ignorés, taille décompressée réelle plafonnée.
- Fichiers cachés (`.env`, `.git`…) jamais servis publiquement.
- En-têtes de l'admin : CSP stricte (aucun script inline), `X-Frame-Options: DENY`,
  `nosniff`, `no-referrer`, `no-store`.
- `data/admin.json` est créé avec les droits `0600`.

**Isolation des sites.** Les sites et l'admin partagent le même domaine : un script JavaScript
présent dans un site importé s'exécute sur la même origine que l'admin. Si vous importez du
code que vous ne maîtrisez pas, activez `SITE_ISOLATION=1` : les pages des sites sont alors
« sandboxées » (origine opaque) et ne peuvent plus agir avec votre session admin — en
contrepartie, `localStorage` et les cookies ne fonctionnent plus dans les sites. L'idéal reste
de servir l'admin sur un sous-domaine séparé.

## Corbeille

Chaque suppression, remplacement par un import, enregistrement dans l'éditeur ou restauration garde
ce qu'il fait disparaître dans `data/trash/`, pendant 30 jours :

- **restaurer** remet tout en place ; la version présente à ce moment part à son tour à la corbeille ;
- un site supprimé revient avec ses fichiers, ses réglages et ses statistiques, sous un autre nom si
  le sien a été repris ;
- réimporter un fichier identique ne crée rien dans la corbeille et ne change pas sa date : les
  visiteurs ne le retéléchargent pas ;
- l'ancienne version est gardée par un lien physique, donc sans copie, et la nouvelle prend sa place
  d'un coup : aucun visiteur ne tombe sur un fichier manquant ou à moitié écrit.

La corbeille n'a pas de limite de taille : son poids est affiché, et on peut la vider.

## Performances

- Binaire compilé avec LTO et `codegen-units=1`.
- Fichiers de l'administration minifiés et compressés en Brotli au maximum au démarrage, avec une
  adresse qui change avec leur contenu : le navigateur les garde un an. La page de connexion ne
  charge que son propre code. Un test fixe le poids maximal de chaque page.
- Fichiers texte des sites (HTML, CSS, JS, SVG, JSON, Markdown…) gardés en mémoire (128 Mo max),
  minifiés puis compressés en Brotli au maximum, au démarrage et après chaque modification. En
  attendant, la compression se fait à la volée. Les fichiers `.br`/`.gz` fournis à côté d'un
  fichier non minifié restent prioritaires.
- Réponse `304` sans contenu quand le navigateur a déjà la bonne version (`ETag`, `Last-Modified`).
- Autres fichiers servis en flux depuis le disque, avec requêtes `Range` (vidéos).
- Registre des sites en mémoire ; imports écrits en flux sur disque, décompression dans un thread
  dédié.

## Minification

Les fichiers `.html`, `.css`, `.js`, `.mjs` sont minifiés (minify-html, lightningcss, oxc), et
recalculés automatiquement quand ils changent. Vos fichiers sur disque ne sont **jamais** modifiés :
vous éditez le code lisible, les visiteurs reçoivent la version compacte.
Les fichiers `*.min.js` / `*.min.css`, les fichiers de plus de 8 Mo et le code contenant une
erreur de syntaxe sont servis tels quels. Les noms de variables globales ne sont jamais renommés,
pour que les scripts qui partagent des variables entre fichiers continuent de fonctionner.
Si un site pose problème, désactivez « Alléger le code » dans ses réglages.

## Optimisation des images

Pour chaque PNG/JPEG, une version WebP (qualité 82) est générée en arrière-plan à l'import
(ou à la première visite) et rangée dans `data/cache/images/`. Les navigateurs qui annoncent
`image/webp` la reçoivent à la place de l'original, sous la même adresse : rien à changer dans
le HTML/CSS. Vos fichiers ne sont jamais modifiés. La version WebP n'est utilisée que si elle
est au moins 10 % plus légère. Désactivable par site (« Alléger les images »).

## Aperçu en direct

Pendant la frappe, le contenu non enregistré est envoyé au serveur comme brouillon (en mémoire)
et l'aperçu (`/_admin/preview/...`, réservé à l'admin connecté) est rechargé en gardant la
position de défilement. Modifier un CSS ou un JS met à jour l'aperçu de la page d'accueil du
site. Les visiteurs ne voient jamais les brouillons ; enregistrer ou fermer les supprime.

## Statistiques

- Aucun cookie et aucune adresse IP stockée : un visiteur unique est une empreinte SHA-256 de
  (sel aléatoire du jour + site + IP + navigateur). Le sel change chaque jour, donc personne ne
  peut être suivi d'un jour à l'autre ; pas besoin de bannière de consentement.
- Seules les pages HTML comptent (pas les images, CSS, JS) ; robots, préchargements, erreurs
  404 et vos propres visites quand vous êtes connecté sont exclus.
- Sources (sites d'où viennent les visiteurs), appareil, navigateur, système et pays sont
  comptés une fois par visiteur et par jour. Le pays est déduit de la langue du navigateur
  (`fr-FR` → France) : aucune base de géolocalisation par IP n'est utilisée.
- Les jours sont découpés selon le fuseau `TZ` (par défaut `Europe/Paris` dans Docker).
- Données dans `data/stats.json`, conservées 3 ans, sauvegardées chaque minute et à l'arrêt.

## Comportement des sites

- `/nom` redirige vers `/nom/` : ainsi les liens relatifs (`css/style.css`, `img/logo.png`)
  de chaque site pointent toujours vers **son** dossier, même si plusieurs sites ont des
  fichiers portant le même nom.
- `/nom/` affiche la page par défaut. Si elle est dans un sous-dossier (`pages/accueil.html`),
  le visiteur est redirigé vers `/nom/pages/accueil.html` pour que ses chemins relatifs restent justes.
- Un dossier `/nom/blog/` affiche `blog/index.html` s'il existe.
- Un fichier `404.html` à la racine d'un site est utilisé comme page d'erreur.
- Un zip dont tout le contenu est dans un unique dossier (`monsite/index.html`, …) est
  décompressé sans ce dossier englobant.

## Langues

La page de connexion et les pages légales existent en français (`/`, `/mentions-legales`,
`/confidentialite`) et en anglais (`/en/`, `/en/legal-notice`, `/en/privacy`). Chaque page indique
ses deux versions (`hreflang`), envoie l'en-tête `Content-Language` et propose un bouton FR/EN ;
un bandeau suggère l'autre langue selon le navigateur, sans redirection, et sa fermeture est gardée
dans le stockage local (`lang-hint-dismissed`). L'interface d'administration, réservée à l'éditeur,
reste en français. Le nom de site `en` est donc réservé.

## Développement

```bash
cargo test                    # serveur, pages, poids des fichiers et icônes
COOKIE_SECURE=0 cargo run     # http://127.0.0.1:8080
```

L'administration est une page unique en JavaScript simple, découpée par vue dans
`assets/js/admin/` et assemblée au démarrage par `src/assets.rs`.
