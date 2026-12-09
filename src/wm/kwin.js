// Loaded into KWin by src/wm/kwin.rs, which sets `switchboard` above this line.
(function () {
    function list() {
        return workspace.windowList ? workspace.windowList() : workspace.clientList();
    }

    function active() {
        return workspace.activeWindow !== undefined ? workspace.activeWindow : workspace.activeClient;
    }

    function key(w) {
        return String(w.internalId);
    }

    function desktop(w) {
        if (w.onAllDesktops) {
            return 0;
        }
        var all = workspace.desktops;
        if (w.desktops !== undefined && all && all.length !== undefined) {
            for (var i = 0; i < all.length; i++) {
                for (var j = 0; j < w.desktops.length; j++) {
                    if (w.desktops[j].id === all[i].id) {
                        return i + 1;
                    }
                }
            }
            return 0;
        }
        return w.desktop > 0 ? w.desktop : 0;
    }

    function snapshot(gone) {
        var now = active();
        var windows = [];
        var all = list();
        for (var i = 0; i < all.length; i++) {
            var w = all[i];
            if (!w.normalWindow || (gone && key(w) === key(gone))) {
                continue;
            }
            var at = w.frameGeometry || w;
            windows.push({
                id: key(w),
                pid: w.pid,
                "class": String(w.resourceClass),
                title: String(w.caption),
                desktop: desktop(w),
                x: Math.round(at.x),
                y: Math.round(at.y)
            });
        }
        return { active: now ? key(now) : null, windows: windows };
    }

    function send(body) {
        callDBus("org.freedesktop.DBus", "/", "org.switchboard.KWin", "Report",
            switchboard.tag, JSON.stringify(body));
    }

    if (switchboard.focus !== null) {
        var target = null;
        var all = list();
        for (var i = 0; i < all.length; i++) {
            if (key(all[i]) === switchboard.focus) {
                target = all[i];
            }
        }
        if (target) {
            if (target.minimized) {
                target.minimized = false;
            }
            if (workspace.activeWindow !== undefined) {
                workspace.activeWindow = target;
            } else {
                workspace.activeClient = target;
            }
        }
        var body = snapshot(null);
        body.found = target !== null;
        send(body);
        return;
    }

    send(snapshot(null));
    if (!switchboard.watch) {
        return;
    }

    function changed() {
        send(snapshot(null));
    }

    var followed = ["captionChanged", "desktopsChanged", "desktopChanged", "minimizedChanged",
        "interactiveMoveResizeFinished", "clientFinishUserMovedResized"];
    function follow(w) {
        for (var i = 0; i < followed.length; i++) {
            if (w[followed[i]]) {
                w[followed[i]].connect(changed);
            }
        }
    }

    function on(name, slot) {
        if (workspace[name]) {
            workspace[name].connect(slot);
        }
    }

    var current = list();
    for (var k = 0; k < current.length; k++) {
        follow(current[k]);
    }
    function added(w) {
        follow(w);
        changed();
    }
    function removed(w) {
        send(snapshot(w));
    }
    on("windowAdded", added);
    on("clientAdded", added);
    on("windowRemoved", removed);
    on("clientRemoved", removed);
    on("windowActivated", changed);
    on("clientActivated", changed);
    on("currentDesktopChanged", changed);
})();
