PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
MANDIR ?= $(PREFIX)/share/man
APPDIR ?= $(PREFIX)/share/applications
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

uninstall:
	for program in $(PROGRAMS); do rm -f "$(DESTDIR)$(BINDIR)/$$program"; done
	for manpage in $(MANPAGES); do rm -f "$(DESTDIR)$(MANDIR)/man1/$$(basename "$$manpage")"; done
	rm -f "$(DESTDIR)$(APPDIR)/f76manager-gui.desktop"

clean:
	$(CARGO) clean
