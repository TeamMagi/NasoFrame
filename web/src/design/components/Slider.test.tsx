import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { Slider } from './Slider';

afterEach(cleanup);

describe('Kaydırıcı', () => {
  it.each(['mm', 'deg', '%'] as const)('değeri ve %s birimini erişilebilir gösterir', (unit) => {
    render(<Slider label="Burun ucu" unit={unit} min={-5} max={5} step={0.5} value={1.5} onChange={vi.fn()} />);
    const displayedUnit = unit === 'deg' ? '°' : unit;
    expect(screen.getByText(`1.5 ${displayedUnit}`)).toBeInTheDocument();
    const slider = screen.getByRole('slider', { name: 'Burun ucu' });
    expect(slider).toHaveValue('1.5');
    expect(slider).toHaveAttribute('aria-valuetext', `1.5 ${displayedUnit}`);
    expect(slider).toHaveAttribute('min', '-5');
    expect(slider).toHaveAttribute('max', '5');
    expect(slider).toHaveAttribute('step', '0.5');
  });

  it('onChange sayı alır ve kontrollü değer yeniden çizilir', () => {
    const onChange = vi.fn();
    const { rerender } = render(<Slider label="Burun ucu" unit="mm" min={-5} max={5} step={0.5} value={0} onChange={onChange} />);
    fireEvent.change(screen.getByRole('slider'), { target: { value: '2.5' } });
    expect(onChange).toHaveBeenCalledExactlyOnceWith(2.5);
    rerender(<Slider label="Burun ucu" unit="mm" min={-5} max={5} step={0.5} value={2.5} onChange={onChange} />);
    expect(screen.getByRole('slider')).toHaveAttribute('aria-valuetext', '2.5 mm');
  });
});
