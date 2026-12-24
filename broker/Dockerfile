# HiveMQ CE with the file RBAC extension (logins and per-topic permissions), used for both the site
# and the DMZ broker. The image's allow-all extension is removed: without it, a client the RBAC
# extension doesn't authenticate is refused.
FROM debian:bookworm-slim AS rbac
ARG RBAC_VERSION=4.6.21
ARG RBAC_SHA256=4873f1c2aa1665ecc8b28e4ba85316eb800a9541451d1de9ca414d50cbd412f1
ADD --checksum=sha256:${RBAC_SHA256} https://github.com/hivemq/hivemq-file-rbac-extension/releases/download/${RBAC_VERSION}/hivemq-file-rbac-extension-${RBAC_VERSION}.zip /tmp/rbac.zip
RUN apt-get update && apt-get install -y --no-install-recommends unzip && rm -rf /var/lib/apt/lists/* \
 && mkdir /ext && cd /ext && unzip -q /tmp/rbac.zip \
 && mv hivemq-file-rbac-extension/hivemq-file-rbac-extension-${RBAC_VERSION}.jar hivemq-file-rbac-extension/rbac.jar \
 && rm hivemq-file-rbac-extension/conf/credentials.xml

FROM hivemq/hivemq-ce:2025.5
USER root
RUN rm -rf /opt/hivemq/extensions/hivemq-allow-all-extension
COPY --from=rbac --chown=10000:0 /ext/hivemq-file-rbac-extension /opt/hivemq/extensions/hivemq-file-rbac-extension
COPY --chown=10000:0 rbac-config.xml /opt/hivemq/extensions/hivemq-file-rbac-extension/conf/config.xml
USER 10000
# The image's run.sh opens remote JMX on 9010 with no authentication and no TLS unless this is false.
ENV HIVEMQ_JMX_ENABLED=false
