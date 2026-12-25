app-name = Store
comment = Application store for the COSMIC desktop
keywords = App;Package;Program;Software;Store;Shop;Repository;Source;Install;Uninstall;Add;Remove;Update;Upgrade;Flatpak;
back = Back
by-name = By {$name}
cancel = Cancel
check-for-updates = Check for updates
checking-for-updates = Checking for updates...
loading = Loading...
close = Close
install = Install
no-installed-applications = No installed applications.
no-updates = All installed applications are up to date.
no-results = No results for "{$search}".
notification-in-progress = Installations and updates are in progress.
open = Open
uninstall = Uninstall
update = Update
update-all = Update all
place-on-desktop = Place on desktop
place-applet = Place applet
place-applet-desc = Choose where to add the applet before refining its position.
panel = Panel
dock = Dock
place-and-refine = Place and refine

# Codec dialog
codec-title = Install additional packages?
codec-header = "{$application}" requires additional packages providing "{$description}".
codec-footer =
    The use of these additional packages may be restricted in some countries.
    You must verify that one of the following is true:
     • These restrictions do not apply in your country of legal residence
     • You have permission to use this software (for example, a patent license)
     • You are using this software for research purposes only
codec-error = There were errors during package installation.
codec-installed = The packages have been installed.

# Progress footer
details = Details
dismiss = Dismiss message
operations-running = {$running} operations running ({$percent}%)...
operations-running-finished = {$running} operations running ({$percent}%), {$finished} finished...

# Repository add error dialog
repository-add-error-title = "Failed to add repository"

# Repository remove dialog
repository-remove-title = Remove "{$name}" repository?
repository-remove-body = Removing this repository will { $dependency ->
    [none] delete
    *[other] remove "{$dependency}" and delete
} the following applications and items. They will need to be reinstalled if the repository is added again.
add = Add
adding = Adding...
remove = Remove
removing = Removing...

# Uninstall Dialog
uninstall-app = Uninstall {$name}?
uninstall-app-warning = Uninstalling {$name} will delete its data.
uninstall-app-flatpak-warning = Uninstalling {$name} will keep its documents and data.
delete-app-data = Permanently delete app data

# Nav Pages
explore = Explore
create = Create
work = Work
develop = Develop
learn = Learn
game = Game
relax = Relax
socialize = Socialize
utilities = Utilities
applets = Applets
installed-apps = Installed apps
updates = Updates

## Applets page
enable-flathub-cosmic = Please enable Flathub and COSMIC Flatpak to see available applets.
manage-repositories = Manage repositories

# Explore Pages
editors-choice = Editor's choice
popular-apps = Popular apps
made-for-cosmic = Made for COSMIC
new-apps = New apps
recently-updated = Recently updated
development-tools = Development tools
scientific-tools = Scientific tools
productivity-apps = Productivity apps
graphics-and-photography-tools = Graphics & photography tools
social-networking-apps = Social networking apps
games = Games
music-and-video-apps = Music & video apps
apps-for-learning = Apps for learning

# Details Page
addons = Addons
source-installed = {$source} (installed)
developer = Developer
app-developers = {$app} Developers
monthly-downloads = Flathub monthly downloads
version = Version {$version}
licenses = Licenses
proprietary = Proprietary
view-more = View more

## App URLs
bug-tracker = Bug tracker
contact = Contact
donation = Donation
faq = FAQ
help = Help
homepage = Homepage
translate = Translate

# Context Pages

## Operations
cancelled = Cancelled
operations = Operations
no-operations = No operations in history.
pending = Pending
failed = Failed
complete = Complete

## Settings
settings = Settings

## Release notes
latest-version = Latest version
no-description = No description available.
system-package-updates = Package updates

## System package names
system-packages = System Packages
flatpak-runtimes = Flatpak Runtimes
system-packages-summary = { $count ->
    [one] { $count } package
   *[other] { $count } packages
}

## Repositories
recommended-flatpak-sources = Recommended Flatpak sources
custom-flatpak-sources = Custom Flatpak sources
import-flatpakrepo = Import .flatpakrepo file to add a custom source
no-custom-flatpak-sources = No custom Flatpak sources
import = Import
no-flatpak = No flatpak support
software-repositories = Software repositories

### Appearance
appearance = Appearance
theme = Theme
match-desktop = Match desktop
dark = Dark
light = Light

## Tablet layout
search-apps = Search apps
discover = Discover
installed-short = Installed
see-all = See all
tablet-watch = Watch and listen
tablet-read = Read
tablet-remote = Work from afar
tablet-draw = Draw and write by hand
tablet-play = Light games
cost = { $download } download, { $installed } on the disk
cost-unknown = The size is not known. Are you online?
cost-loading = Finding out the size…
cost-shared = Includes { $size } of shared parts ({ $runtimes }) that other apps can use, too.
cost-shared-short = Includes { $size } of shared parts that other apps can use, too.
space-free = { $free } free
space-free-of = { $free } free of { $total }
space-tight = Only { $free } would be left.
space-too-small = Not enough space: { $free } free. Remove something first.
space-low = Space is getting low.
storage = Storage
apps-size = Apps: { $size }
runtimes-size = Shared parts: { $size }
data-size = App data: { $size }
remove-unused = Remove unused parts ({ $size })
app-and-data = { $app } app, { $data } data
only-app = { $app }
installing-app = Installing { $name }
updating-app = Updating { $name }
updating-apps = Updating { $count } apps
removing-app = Removing { $name }
removing-unused = Removing unused parts
and-more = and { $count } more
show-more = Show more
show-less = Show less
about-app = About this app
whats-new = What is new in { $version }
up-to-date = Everything is up to date
updates-failed = Updates could not be checked. Are you online?
updates-count = { $count ->
    [one] { $count } update
   *[other] { $count } updates
}
shared-parts = Shared parts
size = Size
source = Source
downloads-month = Downloads a month
license = License
shared-parts-updates = Shared parts: { $count }
remove-unused-title = Remove unused parts, too?
remove-unused-body = No app needs { $size } of shared parts any more. If a new app needs them, they are downloaded again.
keep = Keep
delete-app-data-size = Permanently delete app data ({ $size })
smaller-package = The Debian package { $name } takes only { $size }. In a terminal:
