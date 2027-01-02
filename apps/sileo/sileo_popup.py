from pathlib import Path


def adapt(root: Path) -> None:
    path = root / 'Sileo/UI/TabBarController/TabBarController.swift'
    source = path.read_text()

    def replace(before: str, after: str, count: int = 1) -> None:
        nonlocal source
        if source.count(before) != count:
            raise ValueError('Sileo popup layout differs from the source pin')
        source = source.replace(before, after)

    replace(
        '    private var popupLock = DispatchSemaphore(value: 1)',
        '    private var switchPopupTransitionDepth = 0',
    )
    replace(
        '    override func viewDidLoad() {',
        '    private var switchUsesScenePopupDock: Bool {\n'
        '        if #available(iOS 27.0, *) {\n'
        '            return UIDevice.current.userInterfaceIdiom == .pad\n'
        '                && traitCollection.horizontalSizeClass == .regular\n'
        '        }\n'
        '        return false\n'
        '    }\n\n'
        '    override func viewDidLoad() {',
    )
    replace(
        '        popupLock.wait()\n        defer {\n            popupLock.signal()\n        }',
        '        switchPopupTransitionDepth += 1\n'
        '        defer {\n'
        '            switchPopupTransitionDepth -= 1\n'
        '        }',
        count=4,
    )
    replace(
        '        if UIDevice.current.userInterfaceIdiom == .pad {\n'
        '            self.popupBar.isInlineWithTabBar = true\n'
        '            self.popupBar.tabBarHeight += 1\n'
        '        }',
        '        self.popupBar.isInlineWithTabBar = UIDevice.current.userInterfaceIdiom == .pad\n'
        '            && !switchUsesScenePopupDock\n'
        '        if self.popupBar.isInlineWithTabBar {\n'
        '            self.popupBar.tabBarHeight += 1\n'
        '        }',
    )
    replace(
        '            if UIDevice.current.userInterfaceIdiom == .pad && self.view.frame.width >= 768 {',
        '            if !switchUsesScenePopupDock && UIDevice.current.userInterfaceIdiom == .pad\n'
        '                && self.view.frame.width >= 768 {',
    )
    replace(
        '    override var bottomDockingViewForPopupBar: UIView? {\n        self.tabBar\n    }',
        '    override var bottomDockingViewForPopupBar: UIView? {\n'
        '        switchUsesScenePopupDock ? nil : self.tabBar\n    }',
    )
    replace(
        '    override var defaultFrameForBottomDockingView: CGRect {\n',
        '    override var defaultFrameForBottomDockingView: CGRect {\n'
        '        if switchUsesScenePopupDock { return .zero }\n',
    )
    replace(
        '    override var insetsForBottomDockingView: UIEdgeInsets {\n',
        '    override var insetsForBottomDockingView: UIEdgeInsets {\n'
        '        if switchUsesScenePopupDock { return .zero }\n',
    )
    replace(
        '        if UIDevice.current.userInterfaceIdiom == .pad {\n            self.updatePopup()\n        }',
        '        if UIDevice.current.userInterfaceIdiom == .pad && switchPopupTransitionDepth == 0 {\n'
        '            self.updatePopup()\n        }',
    )
    if 'popupLock' in source:
        raise ValueError('Sileo popup locking differs from the source pin')
    path.write_text(source)
