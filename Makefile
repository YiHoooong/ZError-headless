# ZError headless 镜像：两套配置，同一份源码。
#   make image       瘦身版（默认）  文泉驿字体 + 只留 swrast 软渲染  约 833MB
#   make image-full  全量版          Noto CJK   + 全部 mesa 驱动     约 979MB
#   make run         起瘦身版，映射 8080
#   make run-full    起全量版，映射 8081
#   make logs / make stop

IMAGE      ?= zerror-headless
TAG        ?= 2.3.1
SLIM_PORT     ?= 8080
API_PORT      ?= 3000
FULL_PORT     ?= 8081
FULL_API_PORT ?= 3001

.PHONY: image image-full image-pure run run-full run-pure bare-build bare-run stop logs clean

image:
	docker build -t $(IMAGE):$(TAG) .

image-full:
	docker build \
	  --build-arg CJK_FONT=fonts-noto-cjk \
	  --build-arg SLIM_GL=0 \
	  -t $(IMAGE):$(TAG)-full .

run: image
	-docker rm -f zerror-headless
	docker run -d --name zerror-headless \
	  -p $(SLIM_PORT):8080 -p $(API_PORT):3000 --shm-size=1g \
	  -v zerror-data:/data $(IMAGE):$(TAG)

run-full: image-full
	-docker rm -f zerror-headless-full
	docker run -d --name zerror-headless-full \
	  -p $(FULL_PORT):8080 -p $(FULL_API_PORT):3000 --shm-size=1g \
	  -v zerror-data:/data $(IMAGE):$(TAG)-full

image-pure:
	docker build -f Dockerfile.pure -t $(IMAGE):$(TAG)-pure .

run-pure: image-pure
	-docker rm -f zerror-headless-pure
	docker run -d --name zerror-headless-pure \
	  -p $(SLIM_PORT):8080 -p $(API_PORT):3000 \
	  -v zerror-data:/data $(IMAGE):$(TAG)-pure

bare-build:
	npm run build
	RUSTFLAGS="-C link-arg=-Wl,--as-needed" cargo build --manifest-path src-tauri/Cargo.toml \
	  --release --bin zerror --no-default-features --features pure-headless

bare-run:
	./scripts/run-headless-bare.sh

stop:
	-docker rm -f zerror-headless zerror-headless-full zerror-headless-pure

logs:
	docker logs -f zerror-headless

clean: stop
	-docker rmi $(IMAGE):$(TAG) $(IMAGE):$(TAG)-full
