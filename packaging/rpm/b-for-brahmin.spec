Name:           b-for-brahmin
Version:        0.42.0
Release:        1%{?dist}
Summary:        Fallout 76 mod manager and tools for Linux
License:        MIT
URL:            https://github.com/o1crimsor1o/b_for_brahmin
Source0:        %{name}-%{version}.tar.gz
ExclusiveArch:  x86_64

BuildRequires:  gcc
BuildRequires:  make
Requires:       hicolor-icon-theme
Requires:       libglvnd-egl
Requires:       libglvnd-glx
Requires:       libxkbcommon
Requires:       xdg-desktop-portal
Recommends:     7zip
Recommends:     google-noto-sans-cjk-fonts
Recommends:     libwayland-client
Recommends:     libwayland-cursor
Recommends:     libwayland-egl
Recommends:     libX11
Recommends:     libXcursor
Recommends:     libXi
Recommends:     libxkbcommon-x11
Recommends:     libXrandr
Recommends:     (mpv or ffmpeg-free)
Recommends:     zenity
Provides:       f76manager = %{version}-%{release}
Obsoletes:      f76manager < %{version}-%{release}

# The release builds carry no debug information to split out.
%global debug_package %{nil}

%description
B for Brahmin manages Fallout 76 mods under Steam and Proton, edits the game's
configuration, and opens the game's archives. It comes as a desktop program
and a terminal program that share one mod library and the same settings.
7zip imports .7z and .rar mods, and mpv or ffmpeg plays sounds from archives.

%prep
%autosetup

%build
%make_build build CARGO="cargo --frozen"

%install
make install DESTDIR="%{buildroot}" PREFIX=%{_prefix} BINDIR=%{_bindir} MANDIR=%{_mandir} APPDIR=%{_datadir}/applications ICONDIR=%{_datadir}/icons/hicolor CARGO="cargo --frozen"

%check
cargo test --frozen --all-targets

%files
%license LICENSE.upstream LICENSE.item-search
%doc README.md CHANGELOG.md
%{_bindir}/b-for-brahmin-gui
%{_bindir}/b-for-brahmin-tui
%{_datadir}/applications/b-for-brahmin-gui.desktop
%{_datadir}/icons/hicolor/*/apps/b-for-brahmin-gui.png
%{_mandir}/man1/b-for-brahmin-gui.1*
%{_mandir}/man1/b-for-brahmin-tui.1*

%changelog
* Sat Dec 19 2026 o1CRiMSON1o <166033026+o1crimsor1o@users.noreply.github.com> - 0.42.0-1
- Store sound, interface, strings, script and misc files uncompressed in BA2s.
- Move loose-mod bundling to the separate B for Bundle app.

* Tue Dec 15 2026 o1CRiMSON1o <166033026+o1crimsor1o@users.noreply.github.com> - 0.41.2-1
- Jump between mod search matches with F3 in the terminal program.

* Mon Dec 14 2026 o1CRiMSON1o <166033026+o1crimsor1o@users.noreply.github.com> - 0.41.1-1
- Keep the selected row in the middle of terminal lists while scrolling.

* Sat Dec 12 2026 o1CRiMSON1o <166033026+o1crimsor1o@users.noreply.github.com> - 0.41.0-1
- Save mod packs as JSON for the Publisher instead of publishing them.

* Sat Dec 12 2026 o1CRiMSON1o <166033026+o1crimsor1o@users.noreply.github.com> - 0.40.3-1
- Send NSFW marks and file kinds to the Publisher.

* Thu Dec 03 2026 o1CRiMSON1o <166033026+o1crimsor1o@users.noreply.github.com> - 0.40.2-1
- Package the desktop and terminal programs together.
