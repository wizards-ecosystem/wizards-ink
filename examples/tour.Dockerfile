FROM scratch
COPY bin/wzi bin/wizfiles /wizzy/bin/
COPY lib/wizzy/bin/wizhost /wizzy/lib/wizzy/bin/
COPY lib/wizzy/std/ /wizzy/lib/wizzy/std/
COPY lib/wizzy/toolchain.toml /wizzy/lib/wizzy/
COPY LICENSE-MIT LICENSE-APACHE NOTICE TRADEMARK.md THIRD-PARTY.md third-party-notices.txt /wizzy/
COPY --from=tour / /work/examples/
WORKDIR /work
USER 65532:65532
ENTRYPOINT ["/wizzy/bin/wzi"]
CMD ["run", "examples/site/stock.wzi"]
