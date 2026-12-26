# syntax=docker/dockerfile:1.7

# Stage 1: Build embedded React + Vite + Tailwind SPA
FROM --platform=$BUILDPLATFORM node:22-alpine AS web-builder
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

# Stage 2: Build native Rust release binary (embeds /src/web/dist via rust-embed)
FROM rust:1-bookworm AS rust-builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY apps ./apps
COPY --from=web-builder /src/web/dist ./web/dist
RUN cargo build --release --locked --bin lbb-enhanced

# Stage 3: Minimal hardened non-root runtime image (~24 MiB)
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=rust-builder /src/target/release/lbb-enhanced /usr/local/bin/lbb-enhanced
EXPOSE 8080 5005
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/lbb-enhanced"]
CMD ["ui"]
