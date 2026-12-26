FROM golang:1.26-bookworm AS build
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY . .
RUN CGO_ENABLED=1 go build -tags onnx -ldflags="-s -w" -o /out/server ./cmd/server

FROM debian:bookworm-slim AS onnxruntime
ARG TARGETARCH
# must match the api version in the go binding (onnxruntime_c_api.h ORT_API_VERSION).
# one package for every arch, the hash is of the nupkg
ARG ORT_VERSION=1.29.0
ARG ORT_SHA256=4557021fec4da3924e2e12ff44b1cc50b176de0d2c5c7daa89ab11c208b3a454
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl unzip && rm -rf /var/lib/apt/lists/*
RUN case "$TARGETARCH" in amd64) ORT_ARCH=x64;; arm64) ORT_ARCH=arm64;; *) echo "unsupported arch $TARGETARCH" && exit 1;; esac \
 && curl -fsSL --retry 5 --retry-all-errors -o /tmp/ort.nupkg "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/${ORT_VERSION}/microsoft.ml.onnxruntime.${ORT_VERSION}.nupkg" \
 && echo "${ORT_SHA256}  /tmp/ort.nupkg" | sha256sum -c - \
 && unzip -j /tmp/ort.nupkg "runtimes/linux-${ORT_ARCH}/native/libonnxruntime.so" -d /out && rm /tmp/ort.nupkg

FROM debian:bookworm-slim
# curl is for the compose healthcheck
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/* \
 && adduser --disabled-password --gecos "" --uid 10001 app \
 && mkdir /backups && chown app /backups
ENV ONNXRUNTIME_LIB=/usr/lib/libonnxruntime.so
COPY --from=onnxruntime /out/libonnxruntime.so /usr/lib/
COPY --from=build /out/server /usr/local/bin/server
USER app
EXPOSE 8080
ENTRYPOINT ["server"]
