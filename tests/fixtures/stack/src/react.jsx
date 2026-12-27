import './style.css';
import { Dialog, DialogPanel, DialogTitle, Listbox, ListboxButton, ListboxOption, ListboxOptions, Menu, MenuButton, MenuItem, MenuItems, Switch } from '@headlessui/react';
import { StrictMode, Suspense, lazy, use, useActionState, useDeferredValue, useState } from 'react';
import { createRoot } from 'react-dom/client';

const loaded = fetch('/api/people.json').then((reply) => reply.json());
const Chart = lazy(() => import('./Chart.jsx'));

function People({ filter }) {
  const people = use(loaded).filter(({ name }) => name.toLowerCase().includes(filter.toLowerCase()));
  return <ul id="people">{people.map(({ id, name }) => <li key={id}>{name}</li>)}</ul>;
}

function App() {
  const [filter, setFilter] = useState('');
  const [open, setOpen] = useState(false);
  const [role, setRole] = useState('Reader');
  const [on, setOn] = useState(false);
  const [chart, setChart] = useState(false);
  const [picked, setPicked] = useState('nothing');
  const [saved, save, saving] = useActionState(async (_, data) => {
    await new Promise((resolve) => setTimeout(resolve, 60));
    return `Saved ${data.get('title')}`;
  }, '');
  return (
    <main className="p-6">
      <input id="filter" value={filter} onChange={(event) => setFilter(event.target.value)} className="border" />
      <Suspense fallback={<p>Loading people</p>}><People filter={useDeferredValue(filter)} /></Suspense>
      <form action={save}><input id="title" name="title" required className="border" /><button id="save" disabled={saving}>Save</button></form>
      <output id="saved">{saving ? 'Saving' : saved}</output>
      <Menu><MenuButton id="menu">Options</MenuButton>
        <MenuItems anchor="bottom start" className="z-10 bg-white shadow">
          {['Edit', 'Copy', 'Delete'].map((name) => <MenuItem key={name}><button onClick={() => setPicked(name)}>{name}</button></MenuItem>)}
        </MenuItems></Menu>
      <p id="picked">Picked {picked}</p>
      <Listbox value={role} onChange={setRole}><ListboxButton id="role">{role}</ListboxButton>
        <ListboxOptions anchor="bottom" className="z-10 bg-white shadow">{['Reader', 'Editor', 'Owner'].map((name) => <ListboxOption key={name} value={name}>{name}</ListboxOption>)}</ListboxOptions></Listbox>
      <Switch id="switch" checked={on} onChange={setOn} className="inline-flex h-6 w-11 rounded-full bg-gray-300 data-checked:bg-blue-600"><span className="size-4 rounded-full bg-white" /></Switch>
      <button id="open" onClick={() => setOpen(true)}>Open dialog</button>
      <Dialog open={open} onClose={setOpen} className="relative z-50"><div className="fixed inset-0 bg-black/30" />
        <div className="fixed inset-0 flex items-center justify-center"><DialogPanel className="bg-white p-4"><DialogTitle>Confirm it</DialogTitle><input id="reason" /><button id="done" onClick={() => setOpen(false)}>Done</button></DialogPanel></div></Dialog>
      <button id="chart" onClick={() => setChart(true)}>Draw</button>
      {chart && <Suspense fallback="Drawing"><Chart /></Suspense>}
    </main>
  );
}

createRoot(document.getElementById('app')).render(<StrictMode><App /></StrictMode>);
