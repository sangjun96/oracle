ARG UBUNTU_VERSION=26.04
FROM ubuntu:${UBUNTU_VERSION}

ENV DEBIAN_FRONTEND=noninteractive

RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    curl \
    ca-certificates \
  && rm -rf /var/lib/apt/lists/*

# Optionally trust a PEM CA supplied as a BuildKit secret for HTTPS interception.
RUN --mount=type=secret,id=builder_ca \
    if [ -f /run/secrets/builder_ca ]; then \
      cp /run/secrets/builder_ca /usr/local/share/ca-certificates/builder-ca.crt && update-ca-certificates; \
    fi \
  && curl --proto "=https" --tlsv1.2 -sSf https://sh.rustup.rs -o /tmp/rustup-init.sh \
  && sh /tmp/rustup-init.sh -y --profile minimal \
  && rm /tmp/rustup-init.sh \
  && /root/.cargo/bin/cargo --version

ENV PATH="/root/.cargo/bin:${PATH}"

WORKDIR /workspace
