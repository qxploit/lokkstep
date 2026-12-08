# OpenSearch for local development, with the ICU analysis plugin baked in.
# analysis-icu gives Unicode-aware tokenizing, folding and sorting, which matters
# for search across languages with accents (French, etc.).
# Keep this tag in sync with the OpenSearch version: plugins must match it exactly.
FROM opensearchproject/opensearch:3.10.1

# --batch answers "yes" to the permission prompt so the build is non-interactive.
RUN /usr/share/opensearch/bin/opensearch-plugin install --batch analysis-icu
