PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
MANDIR ?= $(PREFIX)/share/man
APPDIR ?= $(PREFIX)/share/applications
ICONDIR ?= $(PREFIX)/share/icons/hicolor
ICON_SIZES := 32 48 64 128 256 512
DESTDIR ?=
CARGO ?= cargo
INSTALL ?= install

# make            build both programs
# make tui        build and install only the terminal program
# make gui        build and install only the desktop program (with its desktop entry and icon)
# make install    build and install both
# make build-tui / make build-gui        build one without installing
# make uninstall-tui / make uninstall-gui / make uninstall
.PHONY: all build build-tui build-gui test tui gui install install-tui install-gui uninstall uninstall-tui uninstall-gui clean

all: build

build:
	$(CARGO) build --release --bins

build-tui:
	$(CARGO) build --release --bin f76manager-tui

build-gui:
	$(CARGO) build --release --bin f76manager-gui

test:
	$(CARGO) test --all-targets

tui: install-tui

gui: install-gui

install: install-tui install-gui

install-tui: build-tui
	$(INSTALL) -d "$(DESTDIR)$(BINDIR)" "$(DESTDIR)$(MANDIR)/man1"
	$(INSTALL) -m 0755 target/release/f76manager-tui "$(DESTDIR)$(BINDIR)/f76manager-tui"
	$(INSTALL) -m 0644 man/f76manager-tui.1 "$(DESTDIR)$(MANDIR)/man1/f76manager-tui.1"

install-gui: build-gui
	$(INSTALL) -d "$(DESTDIR)$(BINDIR)" "$(DESTDIR)$(MANDIR)/man1" "$(DESTDIR)$(APPDIR)"
	$(INSTALL) -m 0755 target/release/f76manager-gui "$(DESTDIR)$(BINDIR)/f76manager-gui"
	$(INSTALL) -m 0644 man/f76manager-gui.1 "$(DESTDIR)$(MANDIR)/man1/f76manager-gui.1"
	$(INSTALL) -m 0644 share/applications/f76manager-gui.desktop "$(DESTDIR)$(APPDIR)/f76manager-gui.desktop"
	for size in $(ICON_SIZES); do $(INSTALL) -D -m 0644 "share/icons/f76manager-gui-$$size.png" "$(DESTDIR)$(ICONDIR)/$${size}x$${size}/apps/f76manager-gui.png"; done
	# the old vault-cog icon shipped as scalable SVG, which desktops would keep preferring over the new PNGs
	rm -f "$(DESTDIR)$(ICONDIR)/scalable/apps/f76manager-gui.svg"
	-if [ -z "$(DESTDIR)" ]; then gtk-update-icon-cache -q -t "$(ICONDIR)" 2>/dev/null; fi

uninstall: uninstall-tui uninstall-gui

uninstall-tui:
	rm -f "$(DESTDIR)$(BINDIR)/f76manager-tui" "$(DESTDIR)$(MANDIR)/man1/f76manager-tui.1"

uninstall-gui:
	rm -f "$(DESTDIR)$(BINDIR)/f76manager-gui" "$(DESTDIR)$(MANDIR)/man1/f76manager-gui.1"
	rm -f "$(DESTDIR)$(APPDIR)/f76manager-gui.desktop"
	for size in $(ICON_SIZES); do rm -f "$(DESTDIR)$(ICONDIR)/$${size}x$${size}/apps/f76manager-gui.png"; done
	rm -f "$(DESTDIR)$(ICONDIR)/scalable/apps/f76manager-gui.svg"

clean:
	$(CARGO) clean
