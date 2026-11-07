# Agentodon site

```sh
cd site
npm ci
npm run dev
```

Open `http://localhost:4321/agentodon/`.

`npm test` builds the static site and checks its copy, links, asset paths, and
absence of client JavaScript. The output is `site/dist/`.

## GitHub Pages, later

The config targets `https://markjaquith.github.io/agentodon/`. There is no custom
domain or server-side code.

Once the repository is on GitHub, set **Settings → Pages → Source** to
**GitHub Actions**, then run the **Publish site** workflow manually. It does not
deploy on push. No repository or Pages settings have been changed automatically.

If the repository name or owner changes, update `site`/`base` in
`astro.config.mjs` and the GitHub link in `src/pages/index.astro`.

## Screenshots

The two figures in `src/pages/index.astro` accept an image URL or `null` for an
explicit placeholder. Put screenshots in `public/screenshots/` and prefix their
URLs with `import.meta.env.BASE_URL` so they work under `/agentodon/`.
