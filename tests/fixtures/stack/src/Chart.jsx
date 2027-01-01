import { useLayoutEffect, useRef, useState } from 'react';

export default function Chart() {
  const box = useRef(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const observer = new ResizeObserver(([entry]) => setWidth(Math.round(entry.contentRect.width)));
    observer.observe(box.current);
    return () => observer.disconnect();
  }, []);
  return <div ref={box} style={{ width: '50%', maxWidth: 320 }}><svg width={width} height="40"><rect id="bar" width={width / 2} height="40" /></svg><p>Width {width}</p></div>;
}
