# memnoth MCP server (stdio transport), packaged from an already built binary.
#
# Stdio variant of ./Dockerfile: same multi-arch staging (one prebuilt
# `memnoth-mcp-<arch>` file per target in the build context, picked by
# buildx's TARGETARCH), but the process speaks MCP over stdin/stdout instead
# of opening an HTTP port. The binary defaults to stdio, so the entrypoint is
# the bare server and its only default argument names the vault on the
# persistent volume.
#
# tools.json beside this file is the `memory` profile's live tools/list
# output, generated from the binary; generate-tools.py in this directory
# carries the regeneration command. Regenerate it whenever the tool surface
# changes, or a catalog build listing tools without running the server will
# read stale definitions.
#
# Unlike ./Dockerfile there is no init script and no root phase: the image
# creates the volume directory owned by the unprivileged runtime user, so a
# fresh volume works out of the box. An existing volume must be writable by
# that user or the server refuses to open its vault.

FROM debian:bookworm-slim

RUN apt-get update -qq \
  && apt-get install -y -qq --no-install-recommends ca-certificates \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /app

ARG TARGETARCH
RUN test -n "${TARGETARCH}" || (echo "TARGETARCH is unset — build with buildx --platform" && exit 1)
ARG VCS_REF
LABEL org.opencontainers.image.revision=$VCS_REF
COPY memnoth-mcp-${TARGETARCH} /usr/local/bin/memnoth-mcp
RUN chmod 0755 /usr/local/bin/memnoth-mcp

# Unprivileged runtime user; owns the vault volume and the working directory.
RUN groupadd --gid 10001 memnoth \
  && useradd --uid 10001 --gid memnoth --create-home --shell /usr/sbin/nologin memnoth \
  && mkdir -p /data/.memnoth \
  && chown -R memnoth:memnoth /data /home/memnoth \
  && chown memnoth:memnoth /app

# Safe defaults: the binary's own default profile, written out so the image's
# tool surface is readable without knowing the default. Stdio needs no HTTP
# bind and no token, so neither is set; the agent profile is refused on stdio
# by the server itself. Override MEMNOTH_MCP_PROFILE to widen or narrow.
ENV HOME=/home/memnoth
ENV MEMNOTH_HOME=/data
ENV MEMNOTH_MCP_PROFILE=memory

# Persistent vault/coord store (MEMNOTH_HOME -> /data/.memnoth/vault.db).
# Declared after the chown above so a fresh volume inherits that ownership.
VOLUME ["/data"]

USER memnoth

STOPSIGNAL SIGTERM

# Readiness: the server's own probe (server/discover, tools/list,
# resources/list, prompts/list) against the same vault. It opens a second,
# brief handle on the WAL-backed vault alongside the serving process.
HEALTHCHECK --interval=30s --timeout=10s --retries=3 --start-period=20s \
  CMD ["memnoth-mcp", "--selftest", "--db", "/data/.memnoth/vault.db"]

ENTRYPOINT ["memnoth-mcp"]
CMD ["--db", "/data/.memnoth/vault.db"]
