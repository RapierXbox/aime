FROM golang:1.26-bookworm AS build
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY . .
RUN CGO_ENABLED=1 go build -tags onnx -ldflags="-s -w" -o /out/server ./cmd/server

FROM debian:bookworm-slim
ARG TARGETARCH
# must match the api version in the go binding (onnxruntime_c_api.h ORT_API_VERSION)
ARG ORT_VERSION=1.29.0
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl unzip && rm -rf /var/lib/apt/lists/* \
 && case "$TARGETARCH" in amd64) ORT_ARCH=x64;; arm64) ORT_ARCH=arm64;; *) echo "unsupported arch $TARGETARCH" && exit 1;; esac \
 && curl -fsSL -o /tmp/ort.nupkg "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/${ORT_VERSION}/microsoft.ml.onnxruntime.${ORT_VERSION}.nupkg" \
 && unzip -j /tmp/ort.nupkg "runtimes/linux-${ORT_ARCH}/native/libonnxruntime.so" -d /usr/lib && rm /tmp/ort.nupkg \
 && adduser --disabled-password --gecos "" --uid 10001 app \
 && mkdir /backups && chown app /backups
ENV ONNXRUNTIME_LIB=/usr/lib/libonnxruntime.so
COPY --from=build /out/server /usr/local/bin/server
USER app
EXPOSE 8080
ENTRYPOINT ["server"]
