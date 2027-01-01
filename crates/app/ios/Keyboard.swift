import UIKit

@objc(KadeKeyboard)
final class KadeKeyboard: UIInputView {
    private static let keyHeight: CGFloat = 44
    private weak var input: UIView?

    @objc(initWithInput:)
    init(input: UIView) {
        self.input = input
        super.init(frame: CGRect(x: 0, y: 0, width: 390, height: Self.keyHeight),
                   inputViewStyle: .keyboard)
        backgroundColor = .secondarySystemBackground
        tintColor = .label
        autoresizingMask = [.flexibleWidth, .flexibleHeight]
        pasteConfiguration = UIPasteConfiguration(forAccepting: NSString.self)

        let row = UIStackView(frame: bounds)
        row.autoresizingMask = .flexibleWidth
        row.distribution = .fillEqually
        let config = UIPasteControl.Configuration()
        config.baseBackgroundColor = .clear
        config.baseForegroundColor = .label
        config.displayMode = .iconOnly
        let paste = UIPasteControl(configuration: config)
        paste.target = self
        row.addArrangedSubview(paste)

        let keys = [("Esc", "escape"), ("Tab", "tab"), ("^C", "ctrl-c"),
                    ("←", "left"), ("↓", "down"), ("↑", "up"), ("→", "right")]
        for (title, key) in keys {
            let action = UIAction { [weak input] _ in input?.sendKey(key) }
            let button = UIButton(type: .system, primaryAction: action)
            button.setTitle(title, for: .normal)
            button.titleLabel?.font = .systemFont(ofSize: 15, weight: .medium)
            button.accessibilityLabel = key
            row.addArrangedSubview(button)
        }
        addSubview(row)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    // UIKit can show just the accessory when a hardware keyboard is attached.
    override func didMoveToWindow() {
        super.didMoveToWindow()
        input?.accessoryHeightChanged(window == nil ? 0 : Self.keyHeight)
    }

    override var intrinsicContentSize: CGSize {
        CGSize(width: UIView.noIntrinsicMetric, height: Self.keyHeight + safeAreaInsets.bottom)
    }

    override func safeAreaInsetsDidChange() {
        super.safeAreaInsetsDidChange()
        invalidateIntrinsicContentSize()
    }

    override func paste(itemProviders: [NSItemProvider]) {
        itemProviders.first?.loadObject(ofClass: NSString.self) { [weak input] value, _ in
            guard let text = value as? String else { return }
            DispatchQueue.main.async {
                guard let input, input.isFirstResponder else { return }
                input.pasteText(text)
            }
        }
    }
}
