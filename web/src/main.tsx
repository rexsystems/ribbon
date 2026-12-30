import { render } from 'preact';
import './lib/style-px';
import './styles/base.css';
import './styles/ui.css';
import './styles/layout.css';
import './styles/pages.css';
import './styles/servers.css';
import './styles/extensions.css';
import './styles/assistant.css';
import './styles/studio.css';
import './styles/look.css';
import { App } from './app';

render(<App />, document.getElementById('app')!);
