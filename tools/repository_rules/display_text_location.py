import re
from pathlib import Path

from tools.source_readers.rust_syntax import nodes

from .rust_files import in_test_module, location

DISPLAY_TEXT = Path('crates/heft-ui/src/en.rs')
ACTIONS = Path('crates/heft-scanner/src/actions.rs')
CRATES_WITH_UI = {'ui', 'window', 'menubar', 'macos'}


def violations(files):
    for file in files:
        if file.path == ACTIONS:
            for text in strings(file):
                if not in_test_module(text):
                    yield f'{location(file, text)}: return ActionReport or ActionError; render text in heft_ui::action_text'
        elif file.crate in CRATES_WITH_UI and file.path != DISPLAY_TEXT:
            for text in strings(file):
                if is_display_text(text):
                    yield f'{location(file, text)}: put display copy in heft-ui/src/en.rs and use tr!(key)'


def strings(file):
    return (node for node in nodes(file.root) if node.type in {'string_literal', 'raw_string_literal'})


def is_display_text(node):
    text = re.sub(r'\{[^{}]*\}', '', node.text.decode().strip('"'))
    return re.search(r'[A-Za-z][ ,:!?…]+[A-Za-z]|[A-Za-z]…', text) or (
        re.search(
            rb'(label|button|hint_text|on_hover_text|RichText::new)\s*$',
            node.parent.parent.text.split(b'(')[0],
        )
        and re.search('[a-zA-Z]', text)
    )
