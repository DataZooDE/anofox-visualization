#!/usr/bin/env bash
# #1017 P5: versioned docs. Next to the latest release at / and master at
# /next/ (pages-site.sh), the previous releases' websites at /<tag>/ — each
# built from its own tag, its builder (the release's web build) at
# /<tag>/app/ — and <site>/versions.json, which the version picker and the
# "not the latest release" note read: {"latest": "<tag>", "older": [tags]}.
#
#   scripts/release/pages-versions.sh <site dir>
#
# VERSIONS_KEEP (default 3): how many releases before the latest to keep. A
# release from before the website (no website/ at its tag) is skipped, and so
# is one whose build fails (with a warning): an old version never blocks the
# deploy of the current ones. Older versions are not indexed by search engines.
# Needs GH_TOKEN / GH_REPO for `gh release`, and the tags fetched.
set -euo pipefail
site="$1"
keep="${VERSIONS_KEEP:-3}"
root_base="${SITE_ROOT_BASE:-/anofox-visualization}"
mkdir -p "$site"

mapfile -t tags < <(gh release list --limit 40 --exclude-drafts --exclude-pre-releases \
  --json tagName -q '.[].tagName')
if [ "${#tags[@]}" -eq 0 ]; then
  echo "versions: no release yet"
  exit 0
fi
latest="${tags[0]}"
older=()
for tag in "${tags[@]:1}"; do
  [ "${#older[@]}" -ge "$keep" ] && break
  if ! git cat-file -e "$tag:website/package.json" 2>/dev/null; then
    echo "versions: $tag has no website/, skipped"
    continue
  fi
  wt="$(mktemp -d)/site-$tag"
  if ! git worktree add -q "$wt" "$tag"; then
    echo "::warning::versions: no worktree for $tag, skipped"
    continue
  fi
  dist="$wt/website/dist"
  if (cd "$wt/website" && npm ci --no-audit --no-fund >/dev/null \
      && SITE_BASE="$root_base/$tag" PUBLIC_SITE_VERSION="$tag" npm run build >/dev/null) \
     && [ -f "$dist/index.html" ]; then
    mkdir -p "$site/$tag/app"
    cp -R "$dist/." "$site/$tag/"
    tmp="$(mktemp -d)"
    if gh release download "$tag" -p "anofox-visualization-web-${tag}.tar.gz" -D "$tmp" 2>/dev/null; then
      tar xzf "$tmp"/*.tar.gz -C "$site/$tag/app" --strip-components=1
      if [ -f website/showcase/site-theme.json ] && [ -f "$site/$tag/app/index.html" ]; then
        scripts/release/site-theme.sh website/showcase/site-theme.json "$site/$tag/app/index.html"
      fi
    else
      echo "::warning::versions: $tag has no web build; its docs are kept without a builder"
    fi
    rm -rf "$tmp"
    find "$site/$tag" -name '*.html' -exec sed -i 's|<head>|<head><meta name="robots" content="noindex">|' {} +
    older+=("$tag")
    echo "versions: /$tag/ = release $tag"
  else
    echo "::warning::versions: the website of $tag did not build, skipped"
  fi
  git worktree remove --force "$wt" || true
done

json_older="$(printf '%s\n' "${older[@]}" | jq -R . | jq -s 'map(select(length > 0))')"
jq -n --arg latest "$latest" --argjson older "$json_older" '{latest: $latest, older: $older}' \
  > "$site/versions.json"
echo "versions: $(cat "$site/versions.json")"
