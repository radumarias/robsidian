# Deploying the web app

The web app (`apps/web`) is fully static: a Vite build in `apps/web/dist` served by a
Cloudflare Worker with static assets only (`apps/web/wrangler.jsonc`, worker name
`robsidian-web`). Unknown paths fall back to `index.html` (single-page app). The app does
not use `SharedArrayBuffer` or any other feature that needs cross-origin isolation, so no
COOP/COEP headers are set. If that changes, add `apps/web/public/_headers`.

## What the owner sets up once

1. In the Cloudflare dashboard, create an API token from the **Edit Cloudflare Workers**
   template (My Profile, API Tokens). Limit it to the account that will host the worker.
2. Copy the **Account ID** (Workers & Pages overview, right-hand side).
3. In the GitHub repository, Settings, Secrets and variables, Actions, add two repository
   secrets: `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`.
4. After the first deploy, open the worker `robsidian-web` in the dashboard, Settings,
   Domains & Routes, and check that the `workers.dev` route and **Preview URLs** are
   enabled. (`wrangler.jsonc` sets `preview_urls: true`; the dashboard shows the result.)
   Add a custom domain there if wanted.

Until both secrets exist, the workflow skips the deploy and prints a notice. It does not fail.

## What the workflow does (`.github/workflows/deploy.yml`)

- Builds the Wasm core and the web app with the same steps as CI.
- Push to `main`: `wrangler deploy` publishes the production version.
- Pull request from the same repository: `wrangler versions upload --preview-alias pr-<number>`
  uploads a version without promoting it, and one PR comment (updated in place) carries the
  preview URL. Pull requests from forks are skipped because they have no secrets.

## Roll back

```sh
cd apps/web
pnpm exec wrangler deployments list     # find the previous version
pnpm exec wrangler rollback [version-id] -m "reason"
```

With no version id, `rollback` returns to the previous deployment. The dashboard (worker,
Deployments) offers the same. Rolling back does not touch the git history; revert the
commit on `main` as well, or the next push deploys it again.
