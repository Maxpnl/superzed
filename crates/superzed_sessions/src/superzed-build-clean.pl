#!/usr/bin/env perl
# superzed-build-clean: tiene sotto un tetto le cartelle di build di cargo.
#
#   superzed-build-clean [--stacca] <data dir di superzed>
#   superzed-build-clean --elenco <data dir di superzed>
#
# Legge il registro <data>/build-dirs (workspace, cartella di build, cartella dei binari finali:
# lo riempie superzed-lock) e per ogni cartella:
#   - toglie le temporanee (superzed-temp/<nome>) ferme da più di 24 h, e quelle che superzed-lock
#     ha segnato scadute a fine chat;
#   - se è gestita: la toglie quando il workspace non c'è più o quando nessuno compila da
#     troppi giorni; se supera il tetto la riporta al 70%, prima le varianti superate dei crate
#     del progetto, poi il resto dal più vecchio.
# Gestita vuol dire: una cartella di soli intermedi (diversa da quella dei binari finali), di un
# solo workspace, col CACHEDIR.TAG di cargo e dentro solo ciò che cargo ci mette. Tutto il resto
# non si tocca. Si cancella solo tenendo il lock di cargo, che copre anche le build di terminale
# ed editor. A SessionEnd superzed-lock la lancia con --stacca.
# Il percorso della cartella viene dalla configurazione di un repo: niente di ciò che si cancella
# può passare da un collegamento simbolico e finire fuori da lì.
# Le unità si riconoscono in due layout: fino a cargo 1.99 <profilo>/.fingerprint/<pacchetto>-<hash>
# coi file in deps/ e build/, da cargo 1.100 <profilo>/build/<pacchetto>/<hash>/. Una cartella
# con dentro qualcosa ma nessuna unità riconosciuta ha un layout che questo script non conosce:
# non si tocca, perché senza date sembrerebbe ferma da sempre.
use strict;
use warnings;
use Cwd ();
use Fcntl qw(:flock);
use File::Path qw(remove_tree);
use JSON::PP ();
use POSIX ();

my $CAP_KB = 40 * 1024 * 1024;
my $IDLE_DAYS = 14;
my $KEEP = 0.7;
my $TEMP_TTL = 24 * 3600;
my $MUTEX_TTL = 3600;
my $TAG_SIGNATURE = 'Signature: 8a477f597d28d172789f06886806bc55';

my $mode = 'clean';
my $detach = 0;
while (@ARGV && $ARGV[0] =~ /^--/) {
    my $flag = shift @ARGV;
    if ($flag eq '--stacca') { $detach = 1 }
    elsif ($flag eq '--elenco') { $mode = 'list' }
    else { die "superzed-build-clean: opzione sconosciuta: $flag\n" }
}
my $data = shift @ARGV // die "uso: superzed-build-clean [--stacca|--elenco] <data dir>\n";
my $registry = "$data/build-dirs";
my $mutex = "$data/build-clean.lock";
my $have_mutex = 0;
my $cargo = $ENV{SUPERZED_LOCK_CARGO} // 'cargo';
my $now = time;

END { rmdir $mutex if $have_mutex }
$SIG{INT} = $SIG{TERM} = sub { exit 1 };

sub children {
    my ($dir) = @_;
    opendir(my $handle, $dir) or return ();
    my @names = grep { $_ ne '.' && $_ ne '..' } readdir $handle;
    closedir $handle;
    return @names;
}

sub mtime { return (lstat $_[0])[9] // 0 }

sub newest_inside {
    my ($dir) = @_;
    my $newest = 0;
    for my $name (children($dir)) {
        my $time = mtime("$dir/$name");
        $newest = $time if $time > $newest;
    }
    return $newest;
}

sub du_kb {
    my ($dir) = @_;
    open(my $pipe, '-|', 'du', '-sk', '--', $dir) or return 0;
    my $line = <$pipe> // '';
    close $pipe;
    return $line =~ /^(\d+)/ ? $1 : 0;
}

# il peso che conta per il tetto: senza le temporanee, che hanno la loro scadenza. Contarle
# farebbe tagliare tutto il progetto per una temporanea grande, senza mai scendere sotto.
sub build_kb {
    my ($build) = @_;
    my $kb = du_kb($build);
    $kb -= du_kb("$build/superzed-temp") if -d "$build/superzed-temp" && !-l "$build/superzed-temp";
    return $kb > 0 ? $kb : 0;
}

sub human {
    my ($kb) = @_;
    return sprintf('%.1f GB', $kb / 1048576) if $kb >= 1048576;
    return sprintf('%d MB', $kb / 1024) if $kb >= 1024;
    return "$kb KB";
}

# i blocchi di un file o di un albero, in KB (una stima: i file con più link contano interi)
sub tree_kb {
    my ($path) = @_;
    my @stat = lstat $path or return 0;
    my $kb = $stat[12] / 2;
    if (-d _ && !-l $path) {
        $kb += tree_kb("$path/$_") for children($path);
    }
    return $kb;
}

# il percorso sta davvero dentro la cartella di build, senza uscirne per un collegamento?
sub inside {
    my ($path, $build) = @_;
    my $root = Cwd::realpath($build) // return 0;
    (my $parent = $path) =~ s{/[^/]+$}{};
    my $real = Cwd::realpath($parent) // return 0;
    return $real eq $root || index($real, "$root/") == 0;
}

# toglie un file o un albero, solo se sta dentro la cartella di build
sub remove_inside {
    my ($path, $build) = @_;
    return unless inside($path, $build);
    if (-d $path && !-l $path) { remove_tree($path, { error => \my $errors }) } else { unlink $path }
}

sub plain_dir { return -d $_[0] && !-l $_[0] }

sub has_cargo_tag {
    my ($build) = @_;
    return 0 if -l "$build/CACHEDIR.TAG";
    open(my $tag, '<', "$build/CACHEDIR.TAG") or return 0;
    my $text = do { local $/; <$tag> } // '';
    close $tag;
    return $text =~ /^\Q$TAG_SIGNATURE\E\s*$/m && $text =~ /cargo/i;
}

sub cargo_found {
    return -x $cargo if $cargo =~ m{/};
    for my $dir (split /:/, $ENV{PATH} // '') {
        return 1 if -x "$dir/$cargo";
    }
    return 0;
}

# cargo metadata del workspace: (cartella di build, cartella dei binari finali, nomi dei pacchetti)
sub metadata {
    my ($workspace) = @_;
    my $pid = open(my $pipe, '-|');
    return unless defined $pid;
    if (!$pid) {
        chdir $workspace or POSIX::_exit(1);
        # un giro di pulizia non deve far scaricare una toolchain
        $ENV{RUSTUP_AUTO_INSTALL} = '0';
        # la pulizia eredita l'ambiente della chat che finisce: con una di queste impostata ogni
        # workspace sembrerebbe compilare altrove, e la sua cartella vera un'orfana
        delete @ENV{qw(CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR CARGO_BUILD_BUILD_DIR)};
        open STDERR, '>', '/dev/null';
        exec { $cargo } $cargo, qw(metadata --format-version 1 --no-deps --offline) or POSIX::_exit(127);
    }
    my $out = do { local $/; <$pipe> } // '';
    close $pipe or return;
    # senza ->utf8: i percorsi restano i byte che cargo ha scritto, come nel registro
    my $json = eval { JSON::PP->new->decode($out) };
    return unless ref $json eq 'HASH';
    my $target = $json->{target_directory} // return;
    my $build = $json->{build_directory} // $target;
    return unless $build =~ m{^/} && $target =~ m{^/};
    my @packages = map { $_->{name} // () } @{ $json->{packages} // [] };
    return ($build, $target, \@packages);
}

# [tetto in KB, giorni] per il workspace, o niente se il suo repo ha `off` o `build no`
sub limits {
    my ($workspace) = @_;
    my ($cap, $days) = ($CAP_KB, $IDLE_DAYS);
    if (-d $workspace) {
        my $pid = open(my $pipe, '-|');
        if (defined $pid && !$pid) {
            open STDERR, '>', '/dev/null';
            exec('git', '-C', $workspace, 'rev-parse', '--path-format=absolute', '--git-common-dir') or POSIX::_exit(127);
        }
        my $common = defined $pid ? (<$pipe> // '') : '';
        close $pipe if defined $pid;
        chomp $common;
        if ($common =~ m{^(/.*)/\.git$} && open(my $conf, '<', "$1/.superzed/lock.conf")) {
            while (my $line = <$conf>) {
                my ($kind, $first, $second) = split ' ', $line;
                next unless defined $kind;
                return if $kind eq 'off';
                next unless $kind eq 'build' && defined $first;
                return if $first eq 'no';
                $cap = $first * 1048576 if $first =~ /^\d+(\.\d+)?$/;
                $days = $second if defined $second && $second =~ /^\d+$/;
            }
            close $conf;
        }
    }
    $cap = $ENV{SUPERZED_BUILD_CAP_KB} if ($ENV{SUPERZED_BUILD_CAP_KB} // '') =~ /^\d+$/;
    return ($cap, $days);
}

# le cartelle dei profili (debug, release, <target>/debug...): quelle che cargo usa per compilare
sub is_profile { return -d "$_[0]/.fingerprint" || -e "$_[0]/.cargo-build-lock" || -e "$_[0]/.cargo-lock" }

sub profiles {
    my ($build) = @_;
    my @found;
    for my $name (children($build)) {
        my $dir = "$build/$name";
        next unless -d $dir && !-l $dir;
        if (is_profile($dir)) { push @found, $dir; next }
        push @found, grep { -d $_ && !-l $_ && is_profile($_) } map { "$dir/$_" } children($dir);
    }
    return @found;
}

# perché la cartella non è una cartella di build di cargo che si può toccare (vuoto se lo è)
sub not_cargo {
    my ($build) = @_;
    return 'percorso non valido' unless $build =~ m{^/[^/]+/[^/]} && $build !~ m{/\.\.?(/|$)};
    return 'è la home' if defined $ENV{HOME} && $build eq $ENV{HOME};
    return 'è un collegamento' if -l $build;
    return 'non ha il CACHEDIR.TAG di cargo' unless has_cargo_tag($build);
    for my $name (children($build)) {
        next if $name =~ /^(CACHEDIR\.TAG|\.rustc_info\.json|\.rustdoc_fingerprint\.json|\.future-incompat-report\.json|\.metabuild|package|\.DS_Store|superzed-temp|tmp)$/;
        my $dir = "$build/$name";
        next if plain_dir($dir) && (is_profile($dir) || grep { plain_dir("$dir/$_") && is_profile("$dir/$_") } children($dir));
        return "contiene altro ($name)";
    }
    return '';
}

sub temps {
    my ($build) = @_;
    my @found;
    # le temporanee stanno in una cartella vera di una cartella di cargo, e sono cartelle vere
    return () unless $build =~ m{^/[^/]+/[^/]} && $build !~ m{/\.\.?(/|$)} && !-l $build;
    return () unless plain_dir("$build/superzed-temp") && has_cargo_tag($build);
    for my $name (sort(children("$build/superzed-temp"))) {
        my $dir = "$build/superzed-temp/$name";
        next unless plain_dir($dir) && !-l "$dir/info";
        # senza `info` (una cancellazione interrotta a metà) resta in vista e scade dalla sua data
        if (!-f "$dir/info") {
            push @found, { dir => $dir, name => $name, chat => '', why => 'senza info', used => mtime($dir) };
            next;
        }
        open(my $info, '<', "$dir/info") or next;
        chomp(my @lines = <$info>);
        close $info;
        push @found, { dir => $dir, name => $name, chat => $lines[0] // '', why => $lines[2] // '', used => mtime("$dir/info") };
    }
    return @found;
}

# la data dell'ultima build: quella dell'unità più recente (0 se non ce ne sono)
sub last_build {
    my ($build) = @_;
    my $newest = 0;
    for my $unit (units($build, [])) {
        $newest = $unit->{time} if $unit->{time} > $newest;
    }
    return $newest;
}

# l'ultimo uso della cartella: una temporanea viva la tiene in uso anche senza build sue
sub last_use {
    my ($build) = @_;
    my $newest = last_build($build);
    for my $temp (temps($build)) {
        $newest = $temp->{used} if $temp->{used} > $newest;
    }
    return $newest;
}

# c'è qualcosa nei profili ma nessuna unità riconosciuta: un layout di cargo che non conosciamo
sub unknown_layout {
    my ($build) = @_;
    return 0 if units($build, []);
    for my $profile (profiles($build)) {
        for my $name (children($profile)) {
            next if $name =~ /^(\.cargo-build-lock|\.cargo-lock|\.DS_Store)$/;
            return 1 if !plain_dir("$profile/$name") || children("$profile/$name");
        }
    }
    return 0;
}

sub read_registry {
    my (@rows, @other);
    open(my $file, '<', $registry) or return ([], []);
    while (my $line = <$file>) {
        chomp $line;
        my ($workspace, $build, $target, @rest) = split /\t/, $line, -1;
        if (!@rest && defined $target && $workspace =~ m{^/} && $build =~ m{^/} && $target =~ m{^/}) {
            # due hook insieme possono aver scritto la stessa riga: vale l'ultima
            @rows = grep { $_->{workspace} ne $workspace } @rows;
            push @rows, { workspace => $workspace, build => $build, target => $target, line => $line };
        } else {
            push @other, $line;
        }
    }
    close $file;
    return (\@rows, \@other);
}

sub owners {
    my ($rows) = @_;
    my %count;
    $count{ $_->{build} }++ for @$rows;
    return \%count;
}

# perché la cartella della riga non è gestita (vuoto se lo è)
sub unmanaged {
    my ($row, $owners) = @_;
    return 'manca' unless -d $row->{build};
    return 'cartella unica, coi binari finali' if $row->{build} eq $row->{target};
    return 'condivisa da più workspace' if ($owners->{ $row->{build} } // 0) > 1;
    my $why = not_cargo($row->{build});
    return $why ? "non è una cartella di build di cargo: $why" : '';
}

sub list {
    my ($rows) = read_registry();
    if (!@$rows) { print "Nessuna cartella di build registrata.\n"; return }
    my $owners = owners($rows);
    for my $row (@$rows) {
        my $why = unmanaged($row, $owners);
        print "$row->{workspace}\n";
        if ($why eq 'manca') { print "  $row->{build}  manca\n"; next }
        my $last = last_build($row->{build});
        my $age = $last ? sprintf('ultima build %d giorni fa', ($now - $last) / 86400)
            : unknown_layout($row->{build}) ? 'layout di cargo non riconosciuto' : 'mai compilata';
        printf "  %s  %s  %s  %s\n", $row->{build}, human(du_kb($row->{build})), $age, $why ? "non gestita ($why)" : 'gestita';
        for my $temp (temps($row->{build})) {
            printf "  temporanea %s  chat %s  ferma da %d h  %s\n", $temp->{dir}, substr($temp->{chat}, 0, 8), ($now - $temp->{used}) / 3600, $temp->{why};
        }
    }
}

my @log_lines;

sub note {
    my ($action, $build, $workspace, $detail) = @_;
    my $line = join("\t", POSIX::strftime('%Y-%m-%d %H:%M', localtime), $action, $build, $workspace, $detail // '');
    push @log_lines, $line;
    print "$line\n" unless $detach;
    if (open(my $log, '>>', "$data/build-clean.log")) {
        print $log "$line\n";
        close $log;
    }
}

# i lock di cargo dei profili, presi senza aspettare; niente se uno è occupato
sub cargo_locks {
    my ($build) = @_;
    my @held;
    for my $profile (profiles($build)) {
        for my $name ('.cargo-build-lock', '.cargo-lock') {
            next unless -f "$profile/$name";
            open(my $lock, '+<', "$profile/$name") or return;
            flock($lock, LOCK_EX | LOCK_NB) or return;
            push @held, $lock;
        }
    }
    return \@held;
}

sub remove_whole {
    my ($action, $build, $workspace) = @_;
    return if -l $build;
    my $before = du_kb($build);
    remove_tree($build, { error => \my $errors });
    note($action, $build, $workspace, human($before) . ' -> ' . (-e $build ? human(du_kb($build)) : '0'));
}

# le unità di una cartella di build: ciò che cargo ricompila insieme o non ricompila affatto
sub units {
    my ($build, $packages) = @_;
    my %own = map { (my $name = $_) =~ tr/-/_/; $name => 1 } @$packages;
    my (@units, %groups);
    for my $profile (profiles($build)) {
        my %deps;
        for my $name (plain_dir("$profile/deps") ? children("$profile/deps") : ()) {
            push @{ $deps{$1} }, "$profile/deps/$name" if $name =~ /-([0-9a-f]{16})(?:\.|$)/;
        }
        for my $name (plain_dir("$profile/.fingerprint") ? children("$profile/.fingerprint") : ()) {
            next unless $name =~ /^(.+)-([0-9a-f]{16})$/;
            my ($package, $hash) = ($1, $2);
            my $dir = "$profile/.fingerprint/$name";
            my @kinds = sort grep { !/^dep-/ && !/\.json$/ && $_ ne 'invoked.timestamp' } children($dir);
            (my $crate = $package) =~ tr/-/_/;
            my @paths = ($dir, @{ $deps{$hash} // [] });
            push @paths, "$profile/build/$name" if plain_dir("$profile/build") && -e "$profile/build/$name";
            my $unit = { paths => \@paths, time => newest_inside($dir), own => $own{$crate} ? 1 : 0 };
            push @units, $unit;
            push @{ $groups{ join("\0", $profile, $package, @kinds) } }, $unit;
        }
        for my $package (plain_dir("$profile/build") ? children("$profile/build") : ()) {
            next unless plain_dir("$profile/build/$package");
            for my $hash (children("$profile/build/$package")) {
                my $dir = "$profile/build/$package/$hash";
                next unless $hash =~ /^[0-9a-f]{16}$/ && plain_dir($dir) && plain_dir("$dir/fingerprint");
                my @kinds = sort grep { !/^dep-/ && !/\.json$/ && $_ ne 'invoked.timestamp' } children("$dir/fingerprint");
                (my $crate = $package) =~ tr/-/_/;
                my $unit = { paths => [$dir], time => newest_inside("$dir/fingerprint") || mtime($dir), own => $own{$crate} ? 1 : 0 };
                push @units, $unit;
                push @{ $groups{ join("\0", $profile, $package, @kinds) } }, $unit;
            }
        }
        for my $name (plain_dir("$profile/incremental") ? children("$profile/incremental") : ()) {
            my $dir = "$profile/incremental/$name";
            (my $crate = $name) =~ s/-[0-9a-z]+$//;
            my $time = mtime($dir);
            my $inside = newest_inside($dir);
            $time = $inside if $inside > $time;
            my $unit = { paths => [$dir], time => $time, own => 1 };
            push @units, $unit;
            push @{ $groups{ join("\0", $profile, 'incremental', $crate) } }, $unit;
        }
    }
    for my $group (values %groups) {
        my @by_age = sort { $b->{time} <=> $a->{time} } @$group;
        shift @by_age;
        $_->{superseded} = 1 for @by_age;
    }
    return @units;
}

sub cut {
    my ($build, $workspace, $packages, $cap, $before) = @_;
    my $goal = $cap * $KEEP;
    my @units = units($build, $packages);
    my @queue = sort { $a->{time} <=> $b->{time} } grep { $_->{own} && $_->{superseded} } @units;
    push @queue, sort { $a->{time} <=> $b->{time} } grep { !($_->{own} && $_->{superseded}) } @units;
    my $size = $before;
    while (@queue) {
        # la stima conta interi i file con più link: si rimisura finché la cartella è davvero sotto
        while (@queue && $size > $goal) {
            my $unit = shift @queue;
            for my $path (@{ $unit->{paths} }) {
                $size -= tree_kb($path);
                remove_inside($path, $build);
            }
        }
        $size = build_kb($build);
        last if $size <= $goal;
    }
    note('taglio', $build, $workspace, human($before) . ' -> ' . human($size));
}

sub clean {
    if ($detach) {
        my $pid = fork();
        exit 0 if !defined $pid || $pid;
        POSIX::setsid();
        open STDIN, '<', '/dev/null';
        open STDOUT, '>', '/dev/null';
        open STDERR, '>', '/dev/null';
    }
    if (!mkdir $mutex) {
        # una pulizia uccisa a metà non deve bloccare le successive per sempre
        exit 0 unless -d $mutex && $now - mtime($mutex) > $MUTEX_TTL;
        rmdir $mutex;
        mkdir $mutex or exit 0;
    }
    $have_mutex = 1;

    my ($rows, $other) = read_registry();
    # prima di tutto e anche senza cargo: fra queste ci sono le temporanee della chat appena finita
    my %swept;
    for my $row (@$rows) {
        next if $swept{ $row->{build} }++;
        for my $temp (temps($row->{build})) {
            next unless $now - $temp->{used} > $TEMP_TTL;
            remove_inside($temp->{dir}, $row->{build});
            note('temporanea', $temp->{dir}, $row->{workspace}, $temp->{chat} eq '' ? $temp->{why} : "chat " . substr($temp->{chat}, 0, 8) . ": $temp->{why}");
        }
    }
    exit 0 unless cargo_found();

    my %seen_line = map { $_->{line} => 1 } @$rows;
    my @moved;
    for my $row (@$rows) {
        next unless -d $row->{workspace};
        my ($build, $target, $packages) = metadata($row->{workspace});
        if (!defined $build) { $row->{unknown} = 1; next }
        $row->{packages} = $packages;
        if ($build ne $row->{build} || $target ne $row->{target}) {
            push @moved, { row => $row, build => $row->{build}, target => $row->{target} } if $build ne $row->{build};
            @$row{qw(build target)} = ($build, $target);
        }
    }
    my $owners = owners($rows);

    # la cartella vecchia di un workspace che ora compila altrove è un'orfana
    for my $move (@moved) {
        my ($row, $old) = ($move->{row}, $move->{build});
        next unless -d $old && $old ne $move->{target} && !$owners->{$old};
        next if not_cargo($old);
        my ($cap) = limits($row->{workspace});
        next unless defined $cap;
        my $locks = temps($old) ? undef : cargo_locks($old);
        if (!$locks) {
            # una temporanea viva o una build in corso: la riga resta sulla cartella vecchia, così
            # la temporanea resta valida e il prossimo giro ci riprova
            @$row{qw(build target unknown)} = ($old, $move->{target}, 1);
            next;
        }
        remove_whole('orfana', $old, $row->{workspace});
    }

    my @kept;
    for my $row (@$rows) {
        my $gone = !-d $row->{workspace};
        if (!-d $row->{build}) {
            # cartella assente col workspace presente: disco smontato o mai compilato, la riga resta
            push @kept, $row unless $gone;
            next;
        }
        push @kept, $row;
        next if $row->{unknown};
        my $why = unmanaged($row, $owners);
        if ($why) {
            note("saltata: $why", $row->{build}, $row->{workspace}) if $why =~ /^non è una cartella/;
            next;
        }
        my ($cap, $days) = limits($row->{workspace});
        next unless defined $cap;
        my $locks = cargo_locks($row->{build});
        if (!$locks) { note('saltata: cargo sta compilando', $row->{build}, $row->{workspace}); next }
        if ($gone) {
            # una temporanea viva è di una chat che ci sta lavorando: l'orfana aspetta che scada
            next if temps($row->{build});
            remove_whole('orfana', $row->{build}, $row->{workspace});
            pop @kept unless -e $row->{build};
        } elsif (unknown_layout($row->{build})) {
            note('saltata: nessuna unità di cargo riconosciuta', $row->{build}, $row->{workspace});
        } elsif ($now - last_use($row->{build}) > $days * 86400) {
            remove_whole('ferma', $row->{build}, $row->{workspace});
        } else {
            my $size = build_kb($row->{build});
            cut($row->{build}, $row->{workspace}, $row->{packages} // [], $cap, $size) if $size > $cap;
        }
    }

    # le righe aggiunte dagli hook mentre la pulizia girava non vanno perse
    my ($late) = read_registry();
    my %known = map { $_->{workspace} => 1 } @$rows;
    push @kept, grep { !$known{ $_->{workspace} } && !$seen_line{ $_->{line} } } @$late;
    if (open(my $out, '>', "$registry.tmp")) {
        print $out "$_->{workspace}\t$_->{build}\t$_->{target}\n" for @kept;
        print $out "$_\n" for @$other;
        close $out;
        rename "$registry.tmp", $registry;
    }
    # dopo il registro: una cartella vista durante la pulizia si riguarda al prossimo comando
    if (open(my $seen, '>', "$data/build-seen")) { close $seen }
}

if ($mode eq 'list') { list() } else { clean() }
exit 0;
