# Refonte magazine — plan de réalisation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** donner à l'outil privé sites.arthurp.fr la mise en page du portfolio, une corbeille, un vrai accueil et des réponses préparées d'avance, sans rien changer aux sites hébergés.

**Architecture:** un seul binaire Rust. Au démarrage, `assets.rs` assemble, minifie, compresse et nomme les fichiers de l'interface ; `cache.rs` fait la même chose en arrière-plan pour les fichiers texte des sites. Toute écriture dans un site passe par `trash.rs`, qui garde l'ancienne version avant de la remplacer. L'administration reste une page unique en JavaScript simple, découpée par vue.

**Tech Stack:** Rust 2024, axum 0.8, tower-http 0.7, brotli 9.1.5, minify-html, lightningcss, oxc ; HTML, CSS et JavaScript sans framework.

**Spec:** [docs/superpowers/specs/2026-12-22-refonte-magazine-design.md](../specs/2026-12-22-refonte-magazine-design.md)

## Global Constraints

- CSP inchangée : aucun `style="…"`, `<style>` ni `<script>` sans `src` dans nos pages ; `element.style.x = …` est permis.
- Seule dépendance ajoutée : `brotli = "9.1.5"` (déjà dans `Cargo.lock`).
- `sites.json` et `stats.json` gardent leur format ; la corbeille vit dans `data/trash/`.
- Valeurs de style : celles de `site/site.css` du portfolio (`--blue:#2447d8`, `--ink:#1e252b`, `--paper:#f9f6ee`, `--canvas:#e5e5e1`, `--coral:#f28f70`, `--mint:#dcebe2`, `--yellow:#e7ec7b`, `--mist:#dfe7f7`).
- Thème clair seulement. L'outil n'apparaît pas dans « Mes sites ».
- La balise de mesure `/_a/v.js` reste sur la connexion et les pages légales, nulle part ailleurs.
- Aucune IP, aucun port, aucun secret dans le dépôt. Aucun envoi en ligne sans accord d'Arthur.
- Messages de commit en français, terminés par `Co-Authored-By: Claude Code <noreply@anthropic.com>`.

## Review Focus

1. **Réimporter le même dossier** (la façon normale de mettre un site à jour) : rien en double dans la corbeille, dates inchangées → tâche 4.
2. **Import interrompu, zip abîmé ou trop gros** : le site reste exactement comme avant → tâche 4.
3. **Noms de fichiers avec accents, espaces, `#`, `%`, apostrophes**, y compris les accents décomposés de macOS : ouvrir, chercher, supprimer et restaurer fonctionnent → tâches 3, 5 et 8.
4. **Session expirée pendant qu'on écrit dans l'éditeur** : le texte n'est pas perdu, on peut se reconnecter puis enregistrer → tâche 10.
5. **Restaurer alors que la place est prise** (autre site du même nom, dossier à la place du fichier, site disparu) : un message clair, et rien n'est perdu ni déplacé à moitié → tâche 3.

## Fichiers

| Fichier | Rôle |
|---|---|
| `src/compress.rs` | Brotli maximal, choix de la variante selon le navigateur |
| `src/assets.rs` | CSS, JS, polices et icône de l'interface : assemblés, minifiés, compressés, nommés par empreinte |
| `src/pages.rs` | Pages de l'outil : connexion, administration, pages légales, 404 |
| `src/cache.rs` | Cache mémoire des fichiers texte des sites (remplace `minify::Cache`) |
| `src/minify.rs` | Fonctions de minification seulement |
| `src/trash.rs` | Corbeille : garder, lister, restaurer, purger |
| `src/overview.rs`, `src/search.rs` | Chiffres de l'accueil, recherche de fichiers |
| `src/tests.rs` | Essais de bout en bout par le routeur |
| `assets/css/{base,login,legal,error,admin}.css` | `base` est commun ; chaque page charge un seul fichier assemblé |
| `assets/js/{lang,login}.js`, `assets/js/admin/*.js` | `core, dialogs, upload, home, files, settings, stats, highlight, editor, trash, main` |

---

### Tâche 1 : fichiers de l'interface préparés au démarrage

**Files:** Create `src/compress.rs`, `src/assets.rs`, `src/pages.rs`, `src/tests.rs`, `assets/js/admin/*.js` (découpage de `app.js` sans changement de comportement), `assets/js/login.js` ; Modify `src/main.rs`, `src/util.rs`, `Cargo.toml`, `assets/*.html`, `assets/en/*.html`.

**Interfaces — Produces:**
- `main.rs` : `pub fn app(state: State) -> Router`
- `compress.rs` : `brotli(data: &[u8], quality: i32) -> Vec<u8>` ; `accepts_br(h: &HeaderMap) -> bool` ; `respond(req_method: &Method, h: &HeaderMap, raw: &Bytes, br: Option<&Bytes>) -> Response` (pose `Content-Encoding`, `Content-Length`, `Vary: Accept-Encoding`)
- `util.rs` : `not_modified(h: &HeaderMap, etag: &str, modified: Option<SystemTime>) -> bool` (comparaison faible, `If-None-Match` prioritaire) ; `add_vary(h: &mut HeaderMap, name: &str)`
- `assets.rs` : `all() -> &'static Assets` ; `Assets::url(&self, name: &str) -> &str` ; `Assets::fill(&self, html: &str) -> String` (remplace `{{login.css}}`…) ; route `GET /_admin/assets/{file}`
- `tests.rs` : `T::new()`, `t.get(uri, &[(entête, valeur)])`, `t.admin(méthode, uri, Option<Value>)`, `t.write(rel, octets)` ; réponse avec `status`, `headers`, `body`, `json()`, `text()`

- [ ] Essais : `interface_prete_a_servir` (chaque lien CSS, JS, police et icône des pages répond 200, `immutable`, `br`, contenu décompressé identique à la version non compressée) ; `connexion_sans_code_admin` ; `page_inchangee_304` (connexion : `private, no-cache`, `Vary` contient `Cookie`) ; `admin_jamais_en_cache` (`no-store`) ; `empreinte_inconnue_404` ; `gzip_si_pas_de_brotli`.
- [ ] Les voir échouer : `cargo test`.
- [ ] Implémenter. Empreinte : 12 premiers caractères hexadécimaux du SHA-256 du contenu final. JS de l'administration assemblé dans `(()=>{"use strict";…})();` avant minification.
- [ ] `cargo test` : tout passe ; démarrage mesuré sous 1 s en version finale.
- [ ] Commit.

### Tâche 2 : fichiers texte des sites compressés d'avance

**Files:** Create `src/cache.rs` ; Modify `src/minify.rs`, `src/serve.rs`, `src/images.rs`, `src/sites.rs`, `src/main.rs`.

**Interfaces — Produces:**
- `cache.rs` : `TextCache::new(max: usize) -> Arc<TextCache>` ; `handles(path: &Path) -> bool` ; `get(self: &Arc<Self>, path: &Path, minify: bool) -> Option<Entry>` ; `warm(self: &Arc<Self>, dir: PathBuf, minify: bool)` ; `forget(&self, dir: &Path)` ; `Entry { raw, br: Option<Bytes>, etag, modified, content_type }`
- `sites.rs` : `pub fn refresh(st: &State, name: &str)` — relance `warm` et les images après une modification

Règles : qualité 11 jusqu'à 1 Mo, 9 au-delà ; un seul calcul à la fois ; 128 Mo au plus, les moins récemment servis partent en premier ; le préchauffage s'arrête aux trois quarts. ETag faible, différent selon l'option de minification. Un `.br` fourni à côté d'un fichier non minifié reste utilisé. Variante WebP valable seulement si sa date est exactement celle de l'original.

- [ ] Essais : `brotli_prepare_en_arriere_plan`, `json_svg_et_txt`, `revalidation_304`, `changer_l_option_change_l_etag`, `latin1_intact` (pas de `charset` ajouté), `br_fourni_utilise`, `cache_borne` (le moins récent part), `image_renommee_sans_ancienne_variante`, `isolation_aussi_sur_le_404_du_site`.
- [ ] Les voir échouer, implémenter, tout voir passer, commit.

### Tâche 3 : corbeille

**Files:** Create `src/trash.rs` ; Modify `src/files.rs` (`remove`, `write_content`), `src/sites.rs` (`remove`, `rename`), `src/stats.rs`, `src/main.rs`.

**Interfaces — Produces:**
- `KEEP_DAYS: u64 = 30` ; `Kind { Site, Delete, Replace, Edit, Restore }` ; `Item { kind, site, created, path, at, files, bytes }`
- `Trash::load(data_dir: &Path) -> io::Result<Trash>` ; `open(&self, kind, site, created, path) -> Batch` ; `resume(&self, id, site) -> Option<Batch>` ; `rename_site(&self, from, to, created)` ; `purge(&self, now: u64) -> usize` ; `totals(&self) -> (usize, u64)`
- `Batch::place(&mut self, root, rel, new: &Path) -> io::Result<Placed>` avec `Placed { New, Same, Replaced }` ; `Batch::discard(&mut self, root, rel) -> io::Result<()>` ; `Batch::finish(self) -> Option<String>`
- `stats.rs` : `export(&self, site) -> Option<Value>` ; `import(&self, site, Value)`
- API : `GET /trash` → `{ items: [{ id, kind, site, path, at, days_left, files, bytes, site_exists }], bytes }` ; `POST /trash/{id}/restore` corps `{ to? }` → `{ ok, site, trash }` ; `DELETE /trash/{id}` ; `DELETE /trash`. Les suppressions existantes répondent aussi `{ ok, trash }`.

Règles : identifiant `<13 chiffres>-<6 hexa>`, tout autre format → 404. L'ancienne version est liée (lien physique, sinon copie) dans la corbeille **avant** le remplacement par renommage. Contenu identique → rien ne bouge. Une restauration vérifie tous les conflits avant de toucher quoi que ce soit. Nom de site pris → 409 avec `{ error, name }`.

- [ ] Essais : `fichier_supprime_puis_restaure`, `dossier_supprime_puis_restaure` (avec sous-dossier vide et nom `été #1 100 %.html`), `enregistrer_garde_l_ancienne_version`, `enregistrer_a_l_identique` (date et corbeille inchangées), `restaurer_garde_la_version_actuelle`, `site_supprime_puis_restaure` (fichiers, réglages, statistiques), `site_restaure_sous_un_autre_nom`, `restaurer_sans_le_site` (message, élément gardé), `conflit_dossier_a_la_place_du_fichier` (rien ne bouge), `renommer_un_site_suit`, `purge_apres_30_jours`, `vider`, `identifiant_invalide`, `relue_au_demarrage`, `corbeille_reservee_a_l_admin`.
- [ ] Les voir échouer, implémenter (purge au démarrage puis chaque heure), tout voir passer, commit.

### Tâche 4 : import sans casse

**Files:** Modify `src/files.rs` (`upload`, `extract_zip`).

**Interfaces — Produces:** `POST /sites/{name}/upload?path=&unzip=&trash=<id>` → `{ ok, files, extracted, replaced, unchanged, trash }`. `trash=<id>` poursuit l'entrée ouverte par l'envoi précédent.

Règle : tout est reçu et décompressé dans `data/tmp` ; le site n'est modifié qu'ensuite, par renommages.

- [ ] Essais : `reimport_identique` (`unchanged` = nombre de fichiers, `trash` nul, dates inchangées), `import_garde_les_versions_remplacees`, `zip_abime_ne_change_rien`, `zip_trop_gros_ne_change_rien`, `plusieurs_envois_une_seule_entree`, `meme_fichier_deux_fois` (la corbeille garde la version d'avant l'import), `zip_sans_dossier_englobant` (comportement actuel conservé).
- [ ] Les voir échouer, implémenter, tout voir passer, commit.

### Tâche 5 : chiffres de l'accueil et recherche

**Files:** Create `src/overview.rs`, `src/search.rs` ; Modify `src/stats.rs`, `src/main.rs`.

**Interfaces — Produces:**
- `GET /overview` → `{ days: ["AAAA-MM-JJ" × 7], sites: [{ name, index, index_ok, created, minify, images, files, bytes, modified, visitors: [7 nombres] }], trash: { count, bytes } }`
- `GET /sites/{name}/search?q=` → `{ results: [{ path, dir, size, modified }], more }`, 200 résultats au plus, noms avant chemins
- `search.rs` : `fold(s: &str) -> String` (minuscules, sans accents, accents décomposés compris) ; tous les mots de la requête doivent être présents

- [ ] Essais : `chiffres_de_l_accueil`, `page_par_defaut_absente`, `recherche_sans_accents_ni_majuscules`, `recherche_accents_decomposes`, `recherche_plusieurs_mots`, `recherche_limitee`.
- [ ] Les voir échouer, implémenter, tout voir passer, commit.

### Tâche 6 : pages publiques (connexion, pages légales, 404)

**Files:** Create `assets/css/{base,login,legal,error}.css`, `assets/404.html`, `assets/en/404.html`, `assets/favicon.ico` (celui du portfolio) ; Modify pages HTML publiques, `src/pages.rs`, `src/serve.rs`, `assets/js/login.js`.

**Interfaces — Produces:** `pages::not_found(h: &HeaderMap, site: Option<&str>) -> Response` ; classes communes de `base.css` reprises du portfolio : `.topbar .brand .brand-outil .page-stack .sheet .section-top .index-mark .kicker .heading .title-row .page-meta .btn .website-footer`.

Textes : titre « GESTION / DES SITES. », italique « en ligne, depuis chez moi. », pastille « Accès × privé » ; anglais « SITE / MANAGER. », *online, from my place.*, “Private × access”. 404 : « Hors trajectoire. » / « Off course. », retour vers `/nom/` si le site existe, sinon vers arthurp.fr.

- [ ] Essais : `page_404_dans_la_bonne_langue`, `page_404_ramene_au_site`, `page_404_courte_pour_un_fichier` (corps < 64 octets si `Accept` ne demande pas de HTML), `page_404_du_site_conservee`, `favicon_ico_toujours_absent`, `aucun_style_ni_script_dans_le_html`, `poids_de_la_connexion` (CSS + JS ≤ 8 000 octets en Brotli, contre 22 818 aujourd'hui) ; adapter les essais existants de `util.rs`.
- [ ] Les voir échouer, implémenter, tout voir passer.
- [ ] Contrôle dans Chrome à 1440, 768 et 375 px, FR et EN : pas de défilement horizontal, erreur de mot de passe dans la bonne langue, tout au clavier.
- [ ] Commit.

### Tâche 7 : administration, structure et accueil

**Files:** Rewrite `assets/admin.html`, `assets/css/admin.css`, `assets/js/admin/{core,dialogs,main,home,upload}.js`.

**Interfaces — Produces (dans l'IIFE de l'administration) :** `$(id)`, `el(tag, props, …enfants)`, `icon(name)` (symbole `#i-name` de `admin.html`), `api(method, url, body)`, `toast(message, { error, action: { label, run } })`, `ask({…})`, `openMenu(anchor, items)`, `route()`, `go(site, path, vue)` ; adresses `#`, `#nom/chemin`, `#nom?stats`, `#nom?reglages`, `#?corbeille`.

- [ ] Essais Rust sur les sources : `icones_dessinees` (chaque `icon("x")` a son symbole, aucun emoji d'interface dans le JS), `elements_presents` (chaque `$("id")` existe dans `admin.html`).
- [ ] Implémenter la barre du haut, le routeur, les dialogues, menus et messages, puis l'accueil : cartes du hub, graphique 7 jours, carte jaune « Nouveau site », création par dépôt.
- [ ] Contrôle dans Chrome : déposer un dossier crée le site ; un `.zip` aussi ; nom pris → la question est posée ; fichiers en vrac → nom demandé ; aucun site → la carte jaune seule.
- [ ] Commit.

### Tâche 8 : page d'un site

**Files:** Rewrite `assets/js/admin/{files,settings}.js` ; Modify `admin.html`, `admin.css`.

- [ ] Fichiers : fil d'Ariane, recherche, menus « Nouveau » et « Importer », menu par ligne, dépôt, avertissement si la page par défaut n'existe pas, « Annuler » après une suppression. Réglages : page par défaut, minification, images, nom, téléchargement, suppression.
- [ ] Contrôle dans Chrome, avec un fichier `été #1 100 %.html` : ouvrir, renommer, chercher « ete », supprimer, annuler ; recharger chaque onglet garde l'onglet ; bouton « retour » du navigateur.
- [ ] Commit.

### Tâche 9 : statistiques

**Files:** Rewrite `assets/js/admin/stats.js` ; Modify `admin.html`, `admin.css`.

- [ ] Bande bleue de chiffres, graphique, répartitions, choix de la période gardé dans le navigateur, résumé lisible par un lecteur d'écran.
- [ ] Contrôle dans Chrome avec des données d'un an, une période vide et 24 h.
- [ ] Commit.

### Tâche 10 : éditeur

**Files:** Modify `assets/js/admin/{editor,highlight,core}.js`, `admin.html`, `admin.css`.

- [ ] Habillage ; session expirée : l'éditeur reste ouvert, propose de se reconnecter dans un autre onglet, puis l'enregistrement suivant relit le jeton (`/me`) et réussit.
- [ ] Contrôle dans Chrome : modifier, aperçu, enregistrer, fermer sans enregistrer ; déconnexion dans un autre onglet puis enregistrement.
- [ ] Commit.

### Tâche 11 : vue Corbeille

**Files:** Rewrite `assets/js/admin/trash.js` ; Modify `admin.html`, `admin.css`.

- [ ] Liste, versions successives d'un même fichier regroupées, « Restaurer », « Supprimer définitivement », « Vider la corbeille », corbeille vide, nom demandé si le site existe déjà.
- [ ] Contrôle dans Chrome de chaque action, puis à 375 px.
- [ ] Commit.

### Tâche 12 : vérification finale

**Files:** Modify `README.md`, `src/tests.rs` ; Delete `assets/app.js`, `assets/app.css`, `assets/lang.js` et tout code devenu inutile.

- [ ] Essai `poids_de_l_administration` (CSS + JS ≤ 32 000 octets en Brotli).
- [ ] Mesures avant/après sur la version finale : poids de la première et de la deuxième visite, poids d'une page hébergée, temps de réponse, mémoire, durée de démarrage.
- [ ] Reprise des données d'avant : lancer la version actuelle, créer un site et des visites, puis la nouvelle sur le même dossier ; et retour à l'ancienne.
- [ ] Relecture complète du diff, README à jour, `cargo test`, `cargo clippy`, image Docker non construite (à faire au moment de la mise en ligne).
- [ ] Commit, puis présentation à Arthur en local.
