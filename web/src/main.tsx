import { render } from 'preact';
import './styles/base.css';
import './styles/ui.css';
import './styles/layout.css';
import './styles/pages.css';
import { App } from './app';

render(<App />, document.getElementById('app')!);
