# Refonte magazine de sites.arthurp.fr — conception

Validée par Arthur le 22 décembre 2026 (« Oui » à la proposition complète : style, vitesse et nouvelles fonctions).

## Intention

`sites.arthurp.fr` est l'outil privé avec lequel Arthur met en ligne ses sites statiques. Il en a déjà les couleurs et
les polices, mais pas l'esprit : une fois connecté, on tombe sur une page vide, les icônes sont des emojis et une erreur
de manipulation est définitive. L'outil doit devenir **aussi soigné que le portfolio, agréable tous les jours, et plus
rapide qu'avant**.

## Objectifs

1. **Connexion** : une vraie couverture de magazine. « GESTION DES SITES. » en très grand, une phrase en italique, une
   pastille jaune. La page ne charge que le code dont elle a besoin. Versions française et anglaise.
2. **Accueil** : une carte par site, comme sur le hub, avec les visiteurs des 7 derniers jours, le poids et la dernière
   modification. Déposer un dossier ou un `.zip` crée le site directement.
3. **Page d'un site** : fichiers et statistiques en feuilles, icônes dessinées, réglages rangés dans leur propre onglet,
   recherche de fichiers dans tout le site.
4. **Corbeille** : tout ce qui est supprimé ou écrasé reste récupérable 30 jours (site entier, dossier, fichier, version
   remplacée par un import ou par l'éditeur).
5. **Page 404** : dans le style du portfolio, en français et en anglais.
6. **Vitesse** : tout est compressé d'avance et rien n'est retéléchargé sans changement.

## Non-objectifs

- Pas de changement d'adresse, de statistiques, de mot de passe ni de format des données existantes.
- Pas de gestion de plusieurs comptes, pas de traduction de l'administration (réservée à Arthur, en français).
- L'outil reste privé : il n'entre pas dans le bloc « Mes sites » (décision du 7 décembre 2026).
- Pas de thème sombre (décision du 7 décembre 2026).

## Anti-objectifs (échec même si « ça marche »)

- Un site hébergé qui change d'aspect, d'adresse ou qui devient plus lent.
- Une suppression ou un remplacement qui ne laisse pas de copie dans la corbeille.
- Une restauration qui détruit la version actuelle : elle part à son tour dans la corbeille.
- Un framework, un service externe ou une police chargée depuis un autre domaine.
- Une page de connexion plus lourde qu'aujourd'hui.
- Une IP, un port ou un secret dans ce dépôt public.

## Contraintes

- Un seul binaire Rust, une seule image Docker, le même volume `/data`, les mêmes variables d'environnement.
- Politique de sécurité (CSP) inchangée : aucun script ni style dans le HTML, tout vient du site lui-même.
- Retour à la version précédente possible à tout moment : `sites.json` et `stats.json` gardent leur format, la corbeille
  est un dossier à part (`data/trash/`) que l'ancienne version ignore.
- Style : la référence est le portfolio (`site/site.css`), et la barre du haut celle de regates et homelab
  (« ARTHUR PUECHBERTY. / SITES »). L'icône d'onglet est celle de tous les autres sites.
- Accessibilité au moins égale à l'existant : clavier, lecteur d'écran, contrastes, mouvement réduit, téléphone.

## Approches envisagées

| | Approche | Verdict |
|---|---|---|
| **1** | Garder le binaire Rust et du JavaScript simple ; réécrire le CSS sur la base du portfolio ; préparer tous les fichiers (minifiés, compressés, nommés d'après leur contenu) au démarrage du serveur | **Retenue** : aucune chaîne de construction en plus, le minifieur et Brotli sont déjà dans le binaire |
| 2 | Interface en framework (Svelte, Preact) avec une étape de construction Node | Écartée : une deuxième chaîne d'outils et plus de poids pour un outil à un seul utilisateur |
| 3 | Pages générées par le serveur, presque sans JavaScript | Écartée : l'éditeur, l'aperçu en direct et l'import par glisser-déposer ont besoin de JavaScript de toute façon |

Pour la corbeille :

| | Approche | Verdict |
|---|---|---|
| **A** | Dossier `data/trash/`, une entrée par action, fichiers déplacés ou liés (lien physique) | **Retenue** : instantané, sans copie, sans coupure pour les visiteurs |
| B | Historique complet façon Git | Écartée : bien plus complexe que le besoin |
| C | Instantanés du disque (Proxmox) | Écartée : hors de l'outil, restauration tout-ou-rien |

## Comportement attendu

**Barre du haut.** Logo vers le portfolio, « / Sites » vers l'accueil de l'outil, menu « Sites » (passer d'un site à
l'autre), « Corbeille », « ← arthurp.fr », « Déconnexion ». La barre latérale disparaît.

**Accueil.** Feuille brume « MES SITES. », total des visiteurs de la semaine en phrase à empattements, puis les cartes.
Une carte : numéro, nom, petit graphique des 7 jours, visiteurs, poids, nombre de fichiers, dernière modification, flèche
vers le site en ligne. Si la page par défaut n'existe pas, la carte le dit. La dernière carte, jaune, crée un site.

**Créer en déposant.** Le nom vient du dossier ou du `.zip` (minuscules, sans accents, tirets). Si ce nom est pris,
réservé ou impossible à déduire (fichiers en vrac), l'outil le demande. Le dossier englobant est retiré.

**Page d'un site.** Une feuille avec trois onglets : Fichiers, Statistiques, Réglages. Chaque onglet a son adresse
(rechargement et bouton « retour » fonctionnent). La recherche ignore les accents et les majuscules.

**Corbeille.** Une entrée par action, la plus récente en haut : quoi, quel site, quand, combien de jours restants, poids.
« Restaurer » remet tout en place ; « Supprimer définitivement » et « Vider la corbeille » demandent confirmation.
Après une suppression, le message propose « Annuler ». Un site restauré retrouve ses fichiers, ses réglages et ses
statistiques ; si son nom a été repris, l'outil demande un autre nom. Enregistrer ou réimporter un fichier identique ne
crée pas d'entrée et ne change pas sa date : les visiteurs ne le retéléchargent pas.

**Page 404.** Langue choisie d'après le navigateur. Dans un site existant, elle propose de revenir à l'accueil de ce site.
Un site qui a son propre `404.html` le garde. Pour une image ou un script manquant, la réponse est minimale.

**Vitesse.**
- Fichiers de l'interface : minifiés, Brotli au maximum, nom contenant leur empreinte, gardés un an par le navigateur.
- Fichiers texte des sites : minifiés (si l'option est active) puis Brotli au maximum, préparés au démarrage et après
  chaque modification, gardés en mémoire (128 Mo au plus). Si un fichier n'est pas encore prêt, il est servi aussitôt
  comme aujourd'hui.
- Tests de poids : la page de connexion et l'administration ont un budget vérifié par `cargo test`.

## Ce qui reste au choix du développeur

- Le découpage du code, les textes courts, le dessin des icônes, la mise en page sur téléphone.

## Choix faits par Claude (à vérifier par Arthur)

- Les confirmations avant suppression restent, avec un texte qui rappelle les 30 jours.
- Chaque enregistrement dans l'éditeur garde la version précédente ; la corbeille les regroupe par fichier.
- La corbeille n'a pas de limite de taille : son poids est affiché et on peut la vider.
- Pas d'icône sur les sites hébergés qui n'en ont pas : l'icône ne concerne que les pages de l'outil.
- La page de connexion anglaise affichait l'erreur de mot de passe en français : corrigé au passage.
