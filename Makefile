PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
MANDIR ?= $(PREFIX)/share/man
APPDIR ?= $(PREFIX)/share/applications
ICONDIR ?= $(PREFIX)/share/icons/hicolor
ICON_SIZES := 32 48 64 128 256 512
DESTDIR ?=
CARGO ?= cargo
INSTALL ?= install
VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)

# make            build both programs
# make tui        build and install only the terminal program
# make gui        build and install only the desktop program (with its desktop entry and icon)
# make install    build and install both
# make build-tui / make build-gui        build one without installing
# make uninstall-tui / make uninstall-gui / make uninstall
# make deb / make rpm / make aur        build a Debian, Fedora or Arch package of the committed HEAD into dist/
# make check      lint all Rust targets, run tests, and validate library documentation
.PHONY: all build build-tui build-gui test check tui gui install install-tui install-gui uninstall uninstall-tui uninstall-gui clean deb rpm aur

all: build

build:
	$(CARGO) build --release --bins

build-tui:
	$(CARGO) build --release --bin b-for-brahmin-tui

build-gui:
	$(CARGO) build --release --bin b-for-brahmin-gui

test:
	$(CARGO) test --all-targets

check:
	$(CARGO) clippy --locked --all-targets -- -D warnings
	$(CARGO) test --locked --all-targets
	$(CARGO) test --locked --doc
	$(CARGO) rustdoc --locked --lib -- -D warnings -D missing_docs
	git diff --check
	git diff --cached --check

tui: install-tui

gui: install-gui

install: install-tui install-gui

install-tui: build-tui
	$(INSTALL) -d "$(DESTDIR)$(BINDIR)" "$(DESTDIR)$(MANDIR)/man1"
	$(INSTALL) -m 0755 target/release/b-for-brahmin-tui "$(DESTDIR)$(BINDIR)/b-for-brahmin-tui"
	$(INSTALL) -m 0644 man/b-for-brahmin-tui.1 "$(DESTDIR)$(MANDIR)/man1/b-for-brahmin-tui.1"

install-gui: build-gui
	$(INSTALL) -d "$(DESTDIR)$(BINDIR)" "$(DESTDIR)$(MANDIR)/man1" "$(DESTDIR)$(APPDIR)"
	$(INSTALL) -m 0755 target/release/b-for-brahmin-gui "$(DESTDIR)$(BINDIR)/b-for-brahmin-gui"
	$(INSTALL) -m 0644 man/b-for-brahmin-gui.1 "$(DESTDIR)$(MANDIR)/man1/b-for-brahmin-gui.1"
	$(INSTALL) -m 0644 share/applications/b-for-brahmin-gui.desktop "$(DESTDIR)$(APPDIR)/b-for-brahmin-gui.desktop"
	for size in $(ICON_SIZES); do $(INSTALL) -D -m 0644 "share/icons/b-for-brahmin-gui-$$size.png" "$(DESTDIR)$(ICONDIR)/$${size}x$${size}/apps/b-for-brahmin-gui.png"; done
	-if [ -z "$(DESTDIR)" ]; then gtk-update-icon-cache -q -t "$(ICONDIR)" 2>/dev/null; fi

uninstall: uninstall-tui uninstall-gui

uninstall-tui:
	rm -f "$(DESTDIR)$(BINDIR)/b-for-brahmin-tui" "$(DESTDIR)$(MANDIR)/man1/b-for-brahmin-tui.1"

uninstall-gui:
	rm -f "$(DESTDIR)$(BINDIR)/b-for-brahmin-gui" "$(DESTDIR)$(MANDIR)/man1/b-for-brahmin-gui.1"
	rm -f "$(DESTDIR)$(APPDIR)/b-for-brahmin-gui.desktop"
	for size in $(ICON_SIZES); do rm -f "$(DESTDIR)$(ICONDIR)/$${size}x$${size}/apps/b-for-brahmin-gui.png"; done

clean:
	$(CARGO) clean

deb rpm aur:
	PACKAGE=b-for-brahmin VERSION="$(VERSION)" RPM_SPEC=packaging/rpm/b-for-brahmin.spec PKGBUILD=packaging/aur/PKGBUILD FETCH="cargo fetch --locked" sh packaging/build-package.sh $@
