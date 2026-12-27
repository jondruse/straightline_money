FROM rust:1.100-slim-trixie AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/straightline /straightline
# Empty folders to copy below, because the final image has no shell to make them with.
RUN mkdir -p /empty/data /empty/keys && chmod 700 /empty/data /empty/keys

# No shell and no package manager. Runs as a user without root rights.
FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /straightline /usr/local/bin/straightline
COPY --from=build --chown=nonroot:nonroot /empty/data /data
COPY --from=build --chown=nonroot:nonroot /empty/keys /keys
ENV STRAIGHTLINE_DATA_DIR=/data STRAIGHTLINE_KEY_FILE=/keys/straightline.key
VOLUME ["/data", "/keys"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s CMD ["straightline", "healthcheck"]
ENTRYPOINT ["straightline"]
