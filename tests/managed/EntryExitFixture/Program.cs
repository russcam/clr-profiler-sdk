// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

using System.Runtime.CompilerServices;
using System.Reflection;
using System.Reflection.Emit;

namespace EntryExitFixture;

public static class Program
{
    private static int finallyCount;

    [MethodImpl(MethodImplOptions.NoInlining)]
    public static int Target(int value)
    {
        Console.WriteLine($"BODY value={value}");
        if (value == -1) return -10; // Separate return outside the protected region.
        if (value == -3) throw new InvalidOperationException("expected"); // And a throw.
        try
        {
            if (value == -2) throw new InvalidOperationException("expected");
            switch (value)
            {
                case 0: return 11;
                case 1: return 13;
                case 2: return 17;
                case 3: return 19;
                case 4: return 23;
                case 5: return 29;
                default: return 31;
            }
        }
        finally
        {
            Interlocked.Increment(ref finallyCount);
            Console.WriteLine($"FINALLY value={value}");
        }
    }

    public static int Main()
    {
        if (Environment.GetEnvironmentVariable("CLR_ENTRY_EXIT_DUMP_IL") == "1") PrintExpectedIl();
        int[] inputs = [-1, 0, 1, 2, 3, 4, 5, 6, -2, -3];
        int[] expected = [-10, 11, 13, 17, 19, 23, 29, 31];
        int sum = 0;
        for (int i = 0; i < inputs.Length; i++)
        {
            Console.WriteLine($"CALL value={inputs[i]}");
            try
            {
                int result = Target(inputs[i]);
                if (i >= expected.Length || result != expected[i]) return 2;
                sum += result;
                Console.WriteLine($"RETURN value={inputs[i]} result={result}");
            }
            catch (InvalidOperationException exception) when (inputs[i] < -1 && exception.Message == "expected")
            {
                Console.WriteLine($"THROW value={inputs[i]}");
            }
        }
        Console.WriteLine($"ENTRY_EXIT_RESULT sum={sum} finally={finallyCount}");
        return sum == 133 && finallyCount == 8 ? 0 : 3;
    }

    // Independent offset/opcode/byte oracle from managed reflection, before Target
    // has been JIT-compiled or rewritten. The test compares it to ctx.il_instructions().
    private static void PrintExpectedIl()
    {
        var opcodes = typeof(OpCodes).GetFields(BindingFlags.Public | BindingFlags.Static)
            .Where(field => field.FieldType == typeof(OpCode))
            .Select(field => (OpCode)field.GetValue(null)!)
            .ToDictionary(opcode => unchecked((ushort)opcode.Value));
        var bytes = typeof(Program).GetMethod(nameof(Target))!.GetMethodBody()!.GetILAsByteArray()!;
        int offset = 0;
        while (offset < bytes.Length)
        {
            int start = offset;
            ushort value = bytes[offset++];
            if (value == 0xfe) value = (ushort)(0xfe00 | bytes[offset++]);
            var opcode = opcodes[value];
            int operandLength = opcode.OperandType switch
            {
                OperandType.InlineNone => 0,
                OperandType.ShortInlineBrTarget or OperandType.ShortInlineI or OperandType.ShortInlineVar => 1,
                OperandType.InlineVar => 2,
                OperandType.InlineI8 or OperandType.InlineR => 8,
                OperandType.InlineSwitch => checked(4 + 4 * BitConverter.ToInt32(bytes, offset)),
                OperandType.InlineBrTarget or OperandType.InlineField or OperandType.InlineI
                    or OperandType.InlineMethod or OperandType.InlineSig or OperandType.InlineString
                    or OperandType.InlineTok or OperandType.InlineType or OperandType.ShortInlineR => 4,
                _ => throw new InvalidOperationException($"Unexpected operand type {opcode.OperandType}"),
            };
            offset += operandLength;
            Console.WriteLine($"IL_EXPECTED offset=0x{start:x4} opcode={opcode.Name} bytes={Convert.ToHexString(bytes.AsSpan(start, offset - start)).ToLowerInvariant()}");
        }
    }
}
