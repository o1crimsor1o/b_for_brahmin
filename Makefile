PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
MANDIR ?= $(PREFIX)/share/man
APPDIR ?= $(PREFIX)/share/applications
ICONDIR ?= $(PREFIX)/share/icons/hicolor
ICON_SIZES := 32 48 64 128 256
DESTDIR ?=
CARGO ?= cargo
INSTALL ?= install
PROGRAMS := f76manager-tui f76manager-gui
MANPAGES := man/f76manager-tui.1 man/f76manager-gui.1

.PHONY: all build test install uninstall clean

all: build

build:
	$(CARGO) build --release --bins

test:
	$(CARGO) test --all-targets

install: build
	$(INSTALL) -d "$(DESTDIR)$(BINDIR)" "$(DESTDIR)$(MANDIR)/man1" "$(DESTDIR)$(APPDIR)"
	for program in $(PROGRAMS); do $(INSTALL) -m 0755 "target/release/$$program" "$(DESTDIR)$(BINDIR)/$$program"; done
	for manpage in $(MANPAGES); do $(INSTALL) -m 0644 "$$manpage" "$(DESTDIR)$(MANDIR)/man1/$$(basename "$$manpage")"; done
	$(INSTALL) -m 0644 share/applications/f76manager-gui.desktop "$(DESTDIR)$(APPDIR)/f76manager-gui.desktop"
	for size in $(ICON_SIZES); do $(INSTALL) -D -m 0644 "share/icons/f76manager-gui-$$size.png" "$(DESTDIR)$(ICONDIR)/$${size}x$${size}/apps/f76manager-gui.png"; done
	$(INSTALL) -D -m 0644 share/icons/f76manager-gui.svg "$(DESTDIR)$(ICONDIR)/scalable/apps/f76manager-gui.svg"
	-if [ -z "$(DESTDIR)" ]; then gtk-update-icon-cache -q -t "$(ICONDIR)" 2>/dev/null; fi

uninstall:
	for program in $(PROGRAMS); do rm -f "$(DESTDIR)$(BINDIR)/$$program"; done
	for manpage in $(MANPAGES); do rm -f "$(DESTDIR)$(MANDIR)/man1/$$(basename "$$manpage")"; done
	rm -f "$(DESTDIR)$(APPDIR)/f76manager-gui.desktop"
	for size in $(ICON_SIZES); do rm -f "$(DESTDIR)$(ICONDIR)/$${size}x$${size}/apps/f76manager-gui.png"; done
	rm -f "$(DESTDIR)$(ICONDIR)/scalable/apps/f76manager-gui.svg"

clean:
	$(CARGO) clean
