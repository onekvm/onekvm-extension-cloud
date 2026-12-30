BINARY ?= target/release/onekvm-extension-cloud
PREFIX ?= /usr/local
DESTDIR ?=
VERSION ?= 0.0.0-dev
ARCH ?= unknown

.PHONY: all install test test-web

all:

test:
	cargo test
	$(MAKE) test-web

test-web:
	node --test tests/page.test.cjs

install:
	test -x $(BINARY)
	install -Dm0755 $(BINARY) $(DESTDIR)$(PREFIX)/bin/onekvm-extension-cloud
	install -Dm0644 web/page.js $(DESTDIR)$(PREFIX)/web/page.js
	install -Dm0644 web/logo.svg $(DESTDIR)$(PREFIX)/web/logo.svg
	install -d $(DESTDIR)$(PREFIX)
	sed -e 's/@ARCH@/$(ARCH)/g' -e 's/@VERSION@/$(VERSION)/g' \
		manifest.json.in >$(DESTDIR)$(PREFIX)/manifest.json
	chmod 0644 $(DESTDIR)$(PREFIX)/manifest.json

